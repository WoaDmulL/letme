use std::path::PathBuf;

/// Where `$DISPLAY` points. Only local displays: a TCP display (`host:0`) is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Display {
    /// The sockets to try, in order.
    pub(crate) sockets: Vec<Socket>,
    /// The display number, which picks the cookie in `~/.Xauthority`.
    pub(crate) number: u32,
    pub(crate) screen: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Socket {
    /// A name in Linux's abstract namespace, which has no file.
    Abstract(Vec<u8>),
    Path(PathBuf),
}

/// Reads `:1`, `:1.0`, `unix:1`, and a socket path such as `XQuartz`'s
/// `/private/tmp/com.apple.launchd.x/org.xquartz:0`. As in libxcb, a display number names the
/// abstract socket `/tmp/.X11-unix/X<n>` first, then the file of that name: Xorg and `Xwayland`
/// listen on both, and a private `/tmp` hides only the file. A socket path names only itself.
pub(crate) fn parse_display(text: &str) -> Option<Display> {
    if text.starts_with('/') {
        let (_, number) = text.rsplit_once(':')?;
        let (number, _) = number.split_once('.').unwrap_or((number, ""));
        return Some(Display {
            sockets: vec![Socket::Path(PathBuf::from(text))],
            number: number.parse().ok()?,
            screen: 0,
        });
    }
    let rest = text.strip_prefix("unix").unwrap_or(text);
    let rest = rest.strip_prefix(':')?;
    let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
    let number: u32 = number.parse().ok()?;
    let path = format!("/tmp/.X11-unix/X{number}");
    Some(Display {
        sockets: vec![
            Socket::Abstract(path.clone().into_bytes()),
            Socket::Path(PathBuf::from(path)),
        ],
        number,
        screen: screen.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(number: u32, screen: u8) -> Display {
        let path = format!("/tmp/.X11-unix/X{number}");
        Display {
            sockets: vec![
                Socket::Abstract(path.clone().into_bytes()),
                Socket::Path(PathBuf::from(path)),
            ],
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
    fn a_display_number_names_the_abstract_socket_before_the_file() {
        let display = parse_display(":12").unwrap();
        let file = PathBuf::from("/tmp/.X11-unix/X12");
        let expected = [
            Socket::Abstract(b"/tmp/.X11-unix/X12".to_vec()),
            Socket::Path(file),
        ];
        assert_eq!(display.sockets, expected);
    }

    #[test]
    fn reads_a_socket_path() {
        let display = parse_display("/private/tmp/launchd/org.xquartz:0").unwrap();
        let path = PathBuf::from("/private/tmp/launchd/org.xquartz:0");
        assert_eq!(display.sockets, [Socket::Path(path)]);
        assert_eq!(display.number, 0);
    }

    #[test]
    fn tcp_and_garbage_are_none() {
        for text in ["localhost:0", "", ":", ":x", ":1.x"] {
            assert_eq!(parse_display(text), None, "{text:?}");
        }
    }
}
