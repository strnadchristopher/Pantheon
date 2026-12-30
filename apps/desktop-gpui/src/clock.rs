//! When a message came through, in the person's own time zone.

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A wall-clock moment, as the C library breaks it down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Local {
    year: i32,
    month: usize,
    day: i32,
    hour: i32,
    minute: i32,
}

#[cfg(unix)]
fn local(at: f64) -> Option<Local> {
    let seconds = at as libc::time_t;
    // SAFETY: both pointers are valid for the call, and `tm` is plain data.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&seconds, &mut tm).is_null()).then_some(tm)
    }?;
    Some(Local {
        year: tm.tm_year + 1900,
        month: usize::try_from(tm.tm_mon).ok()?,
        day: tm.tm_mday,
        hour: tm.tm_hour,
        minute: tm.tm_min,
    })
}

#[cfg(windows)]
fn local(at: f64) -> Option<Local> {
    unsafe extern "C" {
        fn _localtime64_s(tm: *mut [i32; 9], time: *const i64) -> i32;
    }
    let mut tm = [0i32; 9];
    // SAFETY: `struct tm` is nine ints in the Universal CRT; both pointers outlive the call.
    let failed = unsafe { _localtime64_s(&mut tm, &(at as i64)) } != 0;
    let [_, minute, hour, day, month, year, ..] = tm;
    (!failed).then_some(Local {
        year: year + 1900,
        month: usize::try_from(month).ok()?,
        day,
        hour,
        minute,
    })
}

fn label(at: Local, now: Local) -> String {
    let half = if at.hour < 12 { "AM" } else { "PM" };
    let hour = match at.hour % 12 {
        0 => 12,
        hour => hour,
    };
    let time = format!("{hour}:{:02} {half}", at.minute);
    let month = MONTHS.get(at.month).copied().unwrap_or_default();
    if (at.year, at.month, at.day) == (now.year, now.month, now.day) {
        time
    } else if at.year == now.year {
        format!("{month} {}, {time}", at.day)
    } else {
        format!("{month} {}, {}, {time}", at.day, at.year)
    }
}

/// Unix seconds now.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0., |elapsed| elapsed.as_secs_f64())
}

/// "3:42 PM" today, "Dec 24, 3:42 PM" before that, with the year once it is another one.
pub fn came_through(at: f64) -> Option<String> {
    (at > 0.)
        .then(|| Some(label(local(at)?, local(now())?)))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_names_its_day_only_when_it_is_not_today() {
        let at = |year, month, day, hour, minute| Local {
            year,
            month,
            day,
            hour,
            minute,
        };
        let now = at(2026, 11, 26, 18, 0);
        assert_eq!(label(at(2026, 11, 26, 15, 42), now), "3:42 PM");
        assert_eq!(label(at(2026, 11, 26, 0, 5), now), "12:05 AM");
        assert_eq!(label(at(2026, 11, 25, 12, 0), now), "Dec 25, 12:00 PM");
        assert_eq!(label(at(2025, 11, 26, 9, 7), now), "Dec 26, 2025, 9:07 AM");
        assert_eq!(came_through(0.), None);
        assert!(came_through(super::now()).is_some_and(|text| !text.contains(',')));
    }
}
