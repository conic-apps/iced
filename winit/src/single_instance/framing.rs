//! The byte framing of a report, for the backends that push one through a channel
//! of their own — a socket stream, a `WM_COPYDATA` payload. The D-Bus backend hands
//! the two fields to the bus as method arguments, so on Linux the module is unused.
#![cfg_attr(target_os = "linux", allow(dead_code))]

use super::Launch;

/// Separates the working directory from the arguments inside a report. The
/// arguments are separated by one, and neither a path nor an argument can hold
/// a NUL, so the first pair is always the boundary between the two fields.
const SEPARATOR: &str = "\0\0";

pub(crate) fn encode(launch: &Launch) -> String {
    format!(
        "{cwd}{SEPARATOR}{args}",
        cwd = launch.cwd,
        args = launch.args.join("\0")
    )
}

pub(crate) fn decode(raw: &str) -> Option<Launch> {
    let (cwd, args) = raw.split_once(SEPARATOR)?;
    Some(Launch {
        cwd: cwd.to_owned(),
        args: args.split('\0').map(str::to_owned).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Launch, decode, encode};

    #[test]
    fn a_report_survives_the_trip() {
        let launch = Launch {
            args: vec!["/usr/bin/my-app".into(), "my-app://open?code=1".into()],
            cwd: "/home/user/Games".into(),
        };
        assert_eq!(decode(&encode(&launch)), Some(launch));
    }

    #[test]
    fn a_field_may_look_like_the_boundary() {
        // `|` is not a separator; only the NUL pair splits a report.
        let launch = Launch {
            args: vec!["my-app".into(), "|not a boundary|".into()],
            cwd: "/home/user/Games|weird".into(),
        };
        assert_eq!(decode(&encode(&launch)), Some(launch));
    }

    #[test]
    fn a_report_of_something_else_is_rejected() {
        assert_eq!(decode("no separator at all"), None);
    }
}
