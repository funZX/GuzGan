//! Absolute pointer position for app-managed window movement on Linux.
//!
//! VcXsrv's window-manager move feedback lags the pointer, so a global
//! pointer reconstructed from reported viewport geometry mixes two origins
//! and makes the window jump when that geometry catches up. The X server
//! reports the pointer in root coordinates directly, in the same coordinate
//! space as [`egui::ViewportCommand::OuterPosition`].

/// Lazily connected X11 query for the pointer in root coordinates.
#[derive(Default)]
pub(crate) struct RootPointerQuery {
    #[cfg(target_os = "linux")]
    state: ConnectionState,
}

impl RootPointerQuery {
    /// Pointer in logical points, or `None` when no X11 query is available.
    pub(crate) fn pointer(
        &mut self,
        pixels_per_point: f32,
    ) -> Option<eframe::egui::Pos2> {
        #[cfg(target_os = "linux")]
        {
            let reply = self.state.connection()?.query().ok()?;
            root_pointer_to_points(reply, pixels_per_point)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pixels_per_point;
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn root_pointer_to_points(
    reply: x11rb::protocol::xproto::QueryPointerReply,
    pixels_per_point: f32,
) -> Option<eframe::egui::Pos2> {
    let scale = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        return None;
    };
    Some(eframe::egui::pos2(
        f32::from(reply.root_x) / scale,
        f32::from(reply.root_y) / scale,
    ))
}

#[cfg(target_os = "linux")]
#[derive(Default)]
enum ConnectionState {
    #[default]
    Uninitialized,
    Unavailable,
    Connected(Box<X11RootPointer>),
}

#[cfg(target_os = "linux")]
impl ConnectionState {
    fn connection(&mut self) -> Option<&X11RootPointer> {
        if matches!(self, Self::Uninitialized) {
            match X11RootPointer::connect() {
                Ok(pointer) => *self = Self::Connected(Box::new(pointer)),
                Err(error) => {
                    log::warn!("X11 root pointer query unavailable: {error}");
                    *self = Self::Unavailable;
                }
            }
        }
        match self {
            Self::Connected(pointer) => Some(&**pointer),
            _ => None,
        }
    }
}

#[cfg(target_os = "linux")]
struct X11RootPointer {
    connection: x11rb::rust_connection::RustConnection,
    root: x11rb::protocol::xproto::Window,
}

#[cfg(target_os = "linux")]
impl X11RootPointer {
    fn connect() -> Result<Self, x11rb::errors::ConnectError> {
        use x11rb::connection::Connection;
        let (connection, screen) = x11rb::connect(None)?;
        let root = connection.setup().roots[screen].root;
        Ok(Self { connection, root })
    }

    fn query(
        &self,
    ) -> Result<x11rb::protocol::xproto::QueryPointerReply, x11rb::errors::ReplyError> {
        use x11rb::protocol::xproto::ConnectionExt;
        self.connection.query_pointer(self.root)?.reply()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::root_pointer_to_points;

    #[cfg(target_os = "linux")]
    fn reply(root_x: i16, root_y: i16) -> x11rb::protocol::xproto::QueryPointerReply {
        use x11rb::protocol::xproto::{KeyButMask, QueryPointerReply};
        QueryPointerReply {
            same_screen: true,
            sequence: 0,
            length: 0,
            root: 0,
            child: 0,
            root_x,
            root_y,
            win_x: 0,
            win_y: 0,
            mask: KeyButMask::default(),
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn root_pointer_converts_pixels_to_logical_points() {
        let pointer = root_pointer_to_points(reply(300, 220), 2.0);
        assert_eq!(pointer, Some(eframe::egui::pos2(150.0, 110.0)));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn root_pointer_rejects_non_positive_scale() {
        assert_eq!(root_pointer_to_points(reply(300, 220), 0.0), None);
        assert_eq!(root_pointer_to_points(reply(300, 220), -1.0), None);
        assert_eq!(root_pointer_to_points(reply(300, 220), f32::NAN), None);
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn root_pointer_is_unavailable_off_linux() {
        let mut query = super::RootPointerQuery::default();
        assert_eq!(query.pointer(1.0), None);
    }
}
