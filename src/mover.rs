use std::error::Error;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{self, ConnectionExt as _, Window};
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;

/// Directions walked in turn. Their sum over a full round is zero, so the
/// pointer keeps its place instead of drifting to a screen corner.
const DIRECTIONS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

/// A single completed move of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerMove {
    pub from: (i32, i32),
    pub to: (i32, i32),
}

/// Moves the pointer through the XTEST extension, which needs no root rights.
pub struct Mover<'a> {
    conn: &'a RustConnection,
    root: Window,
    width: i32,
    height: i32,
    direction: usize,
}

impl<'a> Mover<'a> {
    /// Borrows an existing connection so that the idle jiggle and the keyboard
    /// driver can share one connection to the X server.
    pub fn new(conn: &'a RustConnection, screen: usize) -> Result<Self, Box<dyn Error>> {
        conn.extension_information(xtest::X11_EXTENSION_NAME)?
            .ok_or("XTEST extension is not available on this display")?;

        let (root, width, height) = {
            let info = &conn.setup().roots[screen];
            (
                info.root,
                i32::from(info.width_in_pixels),
                i32::from(info.height_in_pixels),
            )
        };
        Ok(Self {
            conn,
            root,
            width,
            height,
            direction: 0,
        })
    }

    /// Current pointer position in root window coordinates.
    pub fn position(&self) -> Result<(i32, i32), Box<dyn Error>> {
        let reply = self.conn.query_pointer(self.root)?.reply()?;
        Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    /// Moves the pointer by the given vector, mirrored at the screen edges.
    pub fn slide(&mut self, dx: i32, dy: i32, step: i32) -> Result<PointerMove, Box<dyn Error>> {
        let from = self.position()?;
        let to = clamp_to_screen(from, (from.0 + dx * step, from.1 + dy * step), self.width, self.height);
        self.move_pointer(to)?;

        Ok(PointerMove { from, to })
    }

    /// Shifts the pointer one step along the current direction and advances
    /// the walk to the next one.
    pub fn jiggle(&mut self, step: i32) -> Result<PointerMove, Box<dyn Error>> {
        let (dx, dy) = DIRECTIONS[self.direction];
        self.direction = (self.direction + 1) % DIRECTIONS.len();
        self.slide(dx, dy, step)
    }

    /// Presses and releases the left mouse button at the current position.
    pub fn click(&self) -> Result<(), Box<dyn Error>> {
        self.button(xproto::BUTTON_PRESS_EVENT)?;
        self.button(xproto::BUTTON_RELEASE_EVENT)
    }

    fn button(&self, event: u8) -> Result<(), Box<dyn Error>> {
        // detail=1 → left button, deviceid=0 → master pointer. Coordinates are
        // ignored for button events.
        xtest::fake_input(self.conn, event, 1, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?.check()?;
        self.conn.flush()?;
        Ok(())
    }

    fn move_pointer(&self, (x, y): (i32, i32)) -> Result<(), Box<dyn Error>> {
        // detail=0 → absolute coordinates, deviceid=0 → master pointer.
        xtest::fake_input(
            self.conn,
            xproto::MOTION_NOTIFY_EVENT,
            0,
            x11rb::CURRENT_TIME,
            self.root,
            x as i16,
            y as i16,
            0,
        )?
        .check()?;
        self.conn.flush()?;
        Ok(())
    }
}

/// Keeps the target inside the screen. A move that would leave it is mirrored
/// towards the pointer's own side, so the pointer never sticks to an edge.
fn clamp_to_screen(from: (i32, i32), to: (i32, i32), width: i32, height: i32) -> (i32, i32) {
    let (max_x, max_y) = (width - 1, height - 1);
    let x = if (0..=max_x).contains(&to.0) { to.0 } else { from.0 - (to.0 - from.0) };
    let y = if (0..=max_y).contains(&to.1) { to.1 } else { from.1 - (to.1 - from.1) };
    (x.clamp(0, max_x), y.clamp(0, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_return_to_the_start() {
        let (mut x, mut y) = (500, 500);
        for (dx, dy) in DIRECTIONS {
            x += dx;
            y += dy;
        }
        assert_eq!((x, y), (500, 500));
    }

    #[test]
    fn move_inside_the_screen_is_kept() {
        assert_eq!(clamp_to_screen((500, 500), (501, 499), 1920, 1080), (501, 499));
    }

    #[test]
    fn move_past_the_left_edge_is_mirrored() {
        assert_eq!(clamp_to_screen((0, 500), (-1, 500), 1920, 1080), (1, 500));
    }

    #[test]
    fn move_past_the_bottom_edge_is_mirrored() {
        assert_eq!(clamp_to_screen((500, 1079), (500, 1080), 1920, 1080), (500, 1078));
    }

    #[test]
    fn pointer_in_a_corner_is_mirrored_inwards() {
        // Moving out of a corner has to produce a real move, otherwise the
        // idle timer would not be reset.
        assert_eq!(clamp_to_screen((0, 0), (-1, -1), 1920, 1080), (1, 1));
    }

    /// The point of the whole tool: a synthetic move must be counted as user
    /// activity. Needs a running X session and an untouched mouse, so it is
    /// excluded from the default run.
    ///
    /// Check it with: `cargo test -- --ignored`
    #[test]
    #[ignore = "requires an X session and an idle mouse"]
    fn synthetic_move_resets_the_idle_timer() {
        use std::thread::sleep;
        use std::time::Duration;

        use x11rb::protocol::screensaver;

        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        let idle = || screensaver::query_info(&conn, root).unwrap().reply().unwrap().ms_since_user_input;

        // Let the idle timer build up while nothing touches the mouse.
        let mut samples = Vec::new();
        for _ in 0..4 {
            sleep(Duration::from_secs(1));
            samples.push(idle());
        }
        println!("idle samples without input: {samples:?} ms");
        let before = *samples.last().unwrap();

        Mover::new(&conn, screen).unwrap().jiggle(1).unwrap();
        sleep(Duration::from_millis(100));
        let after = idle();
        println!("before={before} ms, after={after} ms");

        assert!(
            before > 1000,
            "idle did not build up, the mouse was moved during the run: {before} ms"
        );
        assert!(after < 500, "idle was not reset: before={before} ms, after={after} ms");
    }
}
