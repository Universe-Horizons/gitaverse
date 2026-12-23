//! Time zones: POSIX rules and `TZif` files built in memory (no system zone files are read).

use std::path::Path;

use super::*;

/// Seconds since the epoch of a UTC date and time.
fn utc(year: i64, month: u8, day: i64, hour: i64, minute: i64) -> i64 {
    days_from_civil(year, month, day) * DAY + hour * 3600 + minute * 60
}

fn rule(s: &str) -> PosixTz {
    PosixTz::parse(s).unwrap_or_else(|| panic!("{s} parses"))
}

/// A version 2 `TZif` file: an empty version 1 block, then the 64-bit transitions, the types
/// (offset, is-DST) and the footer.
fn tzif(transitions: &[(i64, u8)], types: &[(i32, bool)], footer: &str) -> Vec<u8> {
    fn head(out: &mut Vec<u8>, counts: [u32; 6]) {
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0; 15]);
        for c in counts {
            out.extend_from_slice(&c.to_be_bytes());
        }
    }
    let mut out = Vec::new();
    head(&mut out, [0, 0, 0, 0, 1, 4]);
    // The version 1 block: one type (UTC) and its designation.
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(b"UTC\0");
    let time = u32::try_from(transitions.len()).unwrap();
    let typecnt = u32::try_from(types.len()).unwrap();
    head(&mut out, [0, 0, 0, time, typecnt, 4]);
    for (at, _) in transitions {
        out.extend_from_slice(&at.to_be_bytes());
    }
    for (_, index) in transitions {
        out.push(*index);
    }
    for (offset, dst) in types {
        out.extend_from_slice(&offset.to_be_bytes());
        out.push(u8::from(*dst));
        out.push(0);
    }
    out.extend_from_slice(b"ZZZ\0");
    out.push(b'\n');
    out.extend_from_slice(footer.as_bytes());
    out.push(b'\n');
    out
}

#[test]
fn civil_dates_round_trip_and_weekdays_are_right() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    assert_eq!(civil_from_days(-1), (1969, 12, 31));
    // The last Sunday of March 2026 is the 29th; the first Sunday of November 2026 the 1st.
    let march = RuleDate::Month {
        month: 3,
        week: 5,
        weekday: 0,
    };
    assert_eq!(civil_from_days(day_of(2026, march)), (2026, 3, 29));
    let november = RuleDate::Month {
        month: 11,
        week: 1,
        weekday: 0,
    };
    assert_eq!(civil_from_days(day_of(2026, november)), (2026, 11, 1));
    // `J60` is March 1 in every year; `59` is March 1 only outside leap years.
    assert_eq!(
        civil_from_days(day_of(2024, RuleDate::Julian1(60))),
        (2024, 3, 1)
    );
    assert_eq!(
        civil_from_days(day_of(2024, RuleDate::Julian0(59))),
        (2024, 2, 29)
    );
}

#[test]
fn posix_rules_switch_to_daylight_time_at_their_local_times() {
    let europe = rule("CET-1CEST,M3.5.0,M10.5.0/3");
    assert_eq!(europe.offset_at(utc(2026, 1, 15, 12, 0)), 3600);
    assert_eq!(europe.offset_at(utc(2026, 7, 1, 12, 0)), 7200);
    // 02:00 CET on March 29 is 01:00 UTC; 03:00 CEST on October 25 is 01:00 UTC.
    assert_eq!(europe.offset_at(utc(2026, 3, 29, 0, 59)), 3600);
    assert_eq!(europe.offset_at(utc(2026, 3, 29, 1, 0)), 7200);
    assert_eq!(europe.offset_at(utc(2026, 10, 25, 0, 59)), 7200);
    assert_eq!(europe.offset_at(utc(2026, 10, 25, 1, 0)), 3600);

    // The southern hemisphere: daylight time spans the new year.
    let sydney = rule("AEST-10AEDT,M10.1.0,M4.1.0/3");
    assert_eq!(sydney.offset_at(utc(2026, 1, 15, 0, 0)), 11 * 3600);
    assert_eq!(sydney.offset_at(utc(2026, 7, 15, 0, 0)), 10 * 3600);

    // West of UTC, the default daylight offset (one hour) and the US default dates.
    let new_york = rule("EST5EDT");
    assert_eq!(new_york.offset_at(utc(2026, 1, 15, 0, 0)), -5 * 3600);
    assert_eq!(new_york.offset_at(utc(2026, 7, 15, 0, 0)), -4 * 3600);
}

#[test]
fn posix_rules_without_daylight_time_and_quoted_names() {
    assert_eq!(rule("UTC0").offset_at(0), 0);
    assert_eq!(rule("<+0330>-3:30").offset_at(0), 3 * 3600 + 1800);
    assert_eq!(rule("<-03>3").offset_at(0), -3 * 3600);
    assert_eq!(rule("IST-5:30").offset_at(0), 5 * 3600 + 1800);
    for bad in [
        "",
        "C-1",
        "CET",
        "CET-1CEST,M13.1.0,M10.5.0",
        "CET-1CEST,M3.5.0",
    ] {
        assert_eq!(PosixTz::parse(bad), None, "{bad}");
    }
}

#[test]
fn tzif_files_use_their_transitions_then_their_footer() {
    let madrid = tzif(
        &[(utc(1996, 3, 31, 1, 0), 1), (utc(1996, 10, 27, 1, 0), 0)],
        &[(3600, false), (7200, true)],
        "CET-1CEST,M3.5.0,M10.5.0/3",
    );
    // Before the first transition: the first type.
    assert_eq!(tzif_offset(&madrid, utc(1990, 6, 1, 0, 0)), Some(3600));
    assert_eq!(tzif_offset(&madrid, utc(1996, 6, 1, 0, 0)), Some(7200));
    // After the last transition: the footer's rule.
    assert_eq!(tzif_offset(&madrid, utc(2026, 7, 1, 0, 0)), Some(7200));
    assert_eq!(tzif_offset(&madrid, utc(2026, 12, 1, 0, 0)), Some(3600));
    // A file with no transitions at all is its footer (a fixed zone here).
    let fixed = tzif(&[], &[(19_800, false)], "IST-5:30");
    assert_eq!(tzif_offset(&fixed, 0), Some(19_800));
    // Not a `TZif` file.
    assert_eq!(tzif_offset(b"nope", 0), None);
    assert_eq!(tzif_offset(&madrid[..30], 0), None);
}

/// The offset at `t` in the zone of the `TZ` value `tz`.
fn offset_for(tz: Option<&str>, t: i64, read: &dyn Fn(&Path) -> Option<Vec<u8>>) -> Option<i32> {
    zone_for(tz, read)?.offset_at(t)
}

#[test]
fn the_zone_comes_from_tz_or_etc_localtime() {
    let madrid = tzif(&[], &[(3600, false)], "CET-1CEST,M3.5.0,M10.5.0/3");
    // Zone paths are joined natively (`\` on Windows), so the fake compares with `/`.
    let files = |path: &Path| -> Option<Vec<u8>> {
        match path.to_str()?.replace('\\', "/").as_str() {
            "/etc/localtime" | "/usr/share/zoneinfo/Europe/Madrid" | "/zones/madrid" => {
                Some(madrid.clone())
            }
            _ => None,
        }
    };
    let summer = utc(2026, 7, 1, 12, 0);
    assert_eq!(offset_for(None, summer, &files), Some(7200));
    assert_eq!(
        offset_for(Some("Europe/Madrid"), summer, &files),
        Some(7200)
    );
    assert_eq!(
        offset_for(Some(":Europe/Madrid"), summer, &files),
        Some(7200)
    );
    assert_eq!(
        offset_for(Some("/zones/madrid"), summer, &files),
        Some(7200)
    );
    assert_eq!(offset_for(Some("EST5EDT"), summer, &files), Some(-4 * 3600));
    assert_eq!(offset_for(Some(""), summer, &files), Some(0));
    assert_eq!(offset_for(Some("../../etc/passwd"), summer, &files), None);
    assert_eq!(offset_for(Some("Nowhere/Land"), summer, &files), None);
    assert_eq!(offset_for(None, summer, &|_| None), None);
    // Without a zone the times are in UTC.
    assert_eq!(LocalZone(None).offset_minutes(summer * 1000), 0);
    let madrid = LocalZone(zone_for(None, &files));
    assert_eq!(madrid.offset_minutes(summer * 1000), 120);
}
