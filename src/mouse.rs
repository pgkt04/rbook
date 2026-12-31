use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::mem;
use std::rc::Rc;
use std::time::Duration;

use tern_sdk::Waker;
use tern_sdk::term::Terminal;

const CELLS: &[u8] = b"\x1b[?1003h\x1b[?1006h";
const PIXELS: &[u8] = b"\x1b[?1003h\x1b[?1006h\x1b[?1016h";
const OFF: &[u8] = b"\x1b[?1016l\x1b[?1006l\x1b[?1003l";
const START: &[u8] = b"\x1b[<";
const LONGEST: usize = 40;
// How long the start of a report waits for its rest before it counts as keys.
const HOLD: Duration = Duration::from_millis(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Press,
    Move { held: bool },
    Release,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tracking {
    #[default]
    Off,
    Cells,
    Pixels,
}

// Where the pointer is: a cell counted from 1, or a pixel of the terminal's window size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub act: Act,
    pub x: u32,
    pub y: u32,
}

#[derive(Default)]
struct State {
    tracking: Tracking,
    seen: VecDeque<Report>,
}

#[derive(Clone, Default)]
pub struct Mouse(Rc<RefCell<State>>);

impl Mouse {
    // The bytes that change what is reported, if it is not that yet.
    pub fn turn(&self, to: Tracking) -> Vec<u8> {
        let was = mem::replace(&mut self.0.borrow_mut().tracking, to);
        if was == to {
            return Vec::new();
        }
        let off = if was == Tracking::Off { b"" } else { OFF };
        let on = match to {
            Tracking::Off => b"",
            Tracking::Cells => CELLS,
            Tracking::Pixels => PIXELS,
        };
        [off, on].concat()
    }

    pub fn take(&self) -> VecDeque<Report> {
        mem::take(&mut self.0.borrow_mut().seen)
    }
}

// The SDK drops mouse reports as unknown keys, so they are taken out before it reads.
pub struct Tap<T> {
    inner: T,
    mouse: Mouse,
    held: Vec<u8>,
}

impl<T: Terminal> Tap<T> {
    pub fn new(inner: T, mouse: Mouse) -> Tap<T> {
        Tap {
            inner,
            mouse,
            held: Vec::new(),
        }
    }
}

impl<T: Terminal> Terminal for Tap<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.inner.write(bytes)
    }

    fn read(&mut self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<Option<usize>> {
        let wait = if self.held.is_empty() {
            timeout
        } else {
            Some(timeout.map_or(HOLD, |timeout| timeout.min(HOLD)))
        };
        let room = buf.len() - LONGEST;
        let keys = match self.inner.read(&mut buf[..room], wait)? {
            Some(0) => return Ok(Some(0)),
            Some(n) => {
                self.held.extend_from_slice(&buf[..n]);
                let mut state = self.mouse.0.borrow_mut();
                let keys = sift(&mut self.held, &mut state.seen);
                if !state.seen.is_empty()
                    && let Some(waker) = self.inner.waker()
                {
                    waker.wake();
                }
                keys
            }
            None => mem::take(&mut self.held),
        };
        buf[..keys.len()].copy_from_slice(&keys);
        // No bytes would mean that the input is closed.
        Ok((!keys.is_empty()).then_some(keys.len()))
    }

    fn restore(&mut self) -> io::Result<()> {
        let written = self.inner.write(&self.mouse.turn(Tracking::Off));
        self.inner.restore().and(written)
    }

    fn modes(&mut self, paste: bool, kitty: bool) {
        self.inner.modes(paste, kitty);
    }

    fn waker(&self) -> Option<Waker> {
        self.inner.waker()
    }
}

// Moves the reports out of the input and returns the rest. What may be the start of a
// report stays.
fn sift(input: &mut Vec<u8>, seen: &mut VecDeque<Report>) -> Vec<u8> {
    let bytes = mem::take(input);
    let mut keys = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let left = &bytes[at..];
        if START.starts_with(left) {
            input.extend_from_slice(left);
            break;
        }
        if let Some(body) = left.strip_prefix(START) {
            let end = body
                .iter()
                .position(|byte| !matches!(byte, b'0'..=b'9' | b';'));
            match end.map(|end| (end, body[end])) {
                None if left.len() < LONGEST => {
                    input.extend_from_slice(left);
                    break;
                }
                Some((end, last @ (b'M' | b'm'))) => {
                    seen.extend(report(&body[..end], last == b'm'));
                    at += START.len() + end + 1;
                    continue;
                }
                _ => {}
            }
        }
        keys.push(bytes[at]);
        at += 1;
    }
    keys
}

fn report(body: &[u8], released: bool) -> Option<Report> {
    let mut numbers = std::str::from_utf8(body).ok()?.split(';');
    let mut number = || numbers.next()?.parse::<u32>().ok();
    let (code, x, y) = (number()?, number()?, number()?);
    let act = match (code & 0b1110_0000, code & 0b11) {
        (64, 0) => Act::WheelUp,
        (64, 1) => Act::WheelDown,
        (32, button) => Act::Move { held: button == 0 },
        (0, 0) if released => Act::Release,
        (0, 0) => Act::Press,
        _ => return None,
    };
    Some(Report { act, x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hands out one piece of input per read, then times out.
    struct Pieces(VecDeque<&'static [u8]>, Rc<RefCell<Vec<u8>>>);

    impl Terminal for Pieces {
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.1.borrow_mut().extend_from_slice(bytes);
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8], _: Option<Duration>) -> io::Result<Option<usize>> {
            Ok(self.0.pop_front().map(|piece| {
                buf[..piece.len()].copy_from_slice(piece);
                piece.len()
            }))
        }
    }

    fn read(pieces: &[&'static [u8]]) -> (Vec<u8>, Vec<Report>) {
        let mouse = Mouse::default();
        let mut tap = Tap::new(
            Pieces(pieces.iter().copied().collect(), Rc::default()),
            mouse.clone(),
        );
        let (mut keys, mut buf) = (Vec::new(), [0; 256]);
        for _ in 0..=pieces.len() {
            if let Some(n) = tap.read(&mut buf, None).unwrap() {
                assert!(n > 0, "read as closed input");
                keys.extend_from_slice(&buf[..n]);
            }
        }
        (keys, mouse.take().into())
    }

    #[test]
    fn reports_never_reach_the_keys_however_they_are_split() {
        let whole: &'static [u8] = b"a\x1b[<0;12;7Mb\x1b[<32;14;9M\x1b[<0;14;9m\x1b[A";
        let expected = [
            (Act::Press, 12, 7),
            (Act::Move { held: true }, 14, 9),
            (Act::Release, 14, 9),
        ]
        .map(|(act, x, y)| Report { act, x, y });
        for cut in 1..whole.len() {
            let (keys, seen) = read(&[&whole[..cut], &whole[cut..]]);
            assert_eq!(keys, b"ab\x1b[A", "cut at {cut}");
            assert_eq!(seen, expected, "cut at {cut}");
        }
    }

    #[test]
    fn a_lone_escape_and_events_of_the_host_pass_through() {
        assert_eq!(read(&[b"\x1b"]).0, b"\x1b");
        assert_eq!(read(&[b"\x1b[", b"B"]).0, b"\x1b[B");
        let event: &'static [u8] = b"\x1b_tsp;e;{\"ev\":\"ack\"}\x1b\\";
        assert_eq!(read(&[event]), (event.to_vec(), Vec::new()));
    }

    #[test]
    fn hovering_and_the_wheel_are_told_apart_and_other_buttons_ignored() {
        let (keys, seen) = read(&[
            b"\x1b[<35;1;2M\x1b[<64;1;2M\x1b[<65;1;2M",
            b"\x1b[<66;1;2M\x1b[<2;1;2M\x1b[<2;1;2m",
        ]);
        let acts: Vec<_> = seen.iter().map(|report| report.act).collect();
        assert!(keys.is_empty());
        assert_eq!(
            acts,
            [Act::Move { held: false }, Act::WheelUp, Act::WheelDown]
        );
    }

    #[test]
    fn leaving_turns_reports_off_once() {
        let (mouse, written) = (Mouse::default(), Rc::default());
        let mut tap = Tap::new(Pieces(VecDeque::new(), Rc::clone(&written)), mouse.clone());
        tap.restore().unwrap();
        assert!(written.borrow().is_empty());
        assert_eq!(mouse.turn(Tracking::Pixels), PIXELS);
        assert!(mouse.turn(Tracking::Pixels).is_empty());
        tap.restore().unwrap();
        tap.restore().unwrap();
        assert_eq!(*written.borrow(), OFF);
    }
}
