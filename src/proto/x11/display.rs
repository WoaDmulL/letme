use std::path::PathBuf;

/// Where `$DISPLAY` points. Only local displays: a TCP display (`host:0`) is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Display {
    pub(crate) socket: PathBuf,
    /// The display number, which picks the cookie in `~/.Xauthority`.
    pub(crate) number: u32,
    pub(crate) screen: u8,
}

/// Reads `:1`, `:1.0`, `unix:1`, and a socket path such as `XQuartz`'s
/// `/private/tmp/com.apple.launchd.x/org.xquartz:0`.
pub(crate) fn parse_display(text: &str) -> Option<Display> {
    if text.starts_with('/') {
        let (_, number) = text.rsplit_once(':')?;
        let (number, _) = number.split_once('.').unwrap_or((number, ""));
        return Some(Display {
            socket: PathBuf::from(text),
            number: number.parse().ok()?,
            screen: 0,
        });
    }
    let rest = text.strip_prefix("unix").unwrap_or(text);
    let rest = rest.strip_prefix(':')?;
    let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
    let number: u32 = number.parse().ok()?;
    Some(Display {
        socket: PathBuf::from(format!("/tmp/.X11-unix/X{number}")),
        number,
        screen: screen.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(number: u32, screen: u8) -> Display {
        Display {
            socket: PathBuf::from(format!("/tmp/.X11-unix/X{number}")),
            number,
            screen,
        }
    }

    #[test]
    fn reads_local_displays() {
        assert_eq!(parse_display(":1"), Some(local(1, 0)));
        assert_eq!(parse_display(":1.2"), Some(local(1, 2)));
        assert_eq!(parse_display("unix:0"), Some(local(0, 0)));
    }

    #[test]
    fn reads_a_socket_path() {
        let display = parse_display("/private/tmp/launchd/org.xquartz:0").unwrap();
        assert_eq!(
            display.socket,
            PathBuf::from("/private/tmp/launchd/org.xquartz:0")
        );
        assert_eq!(display.number, 0);
    }

    #[test]
    fn tcp_and_garbage_are_none() {
        for text in ["localhost:0", "", ":", ":x", ":1.x"] {
            assert_eq!(parse_display(text), None, "{text:?}");
        }
    }
}
