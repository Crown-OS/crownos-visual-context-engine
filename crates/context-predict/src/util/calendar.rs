use context_core::{Micros, Timestamp};

const SECONDS_PER_DAY: i64 = 86_400;
const HOURS_PER_BUCKET: i64 = 4;
pub(crate) const HOUR_BUCKETS: usize = 6;
/// 1970-01-01 was a Thursday: day 0 is weekday 3 when Monday is 0.
const EPOCH_WEEKDAY: i64 = 3;
const SATURDAY: i64 = 5;

/// The local time of day as E3 sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DayPart {
    pub(crate) hour_bucket: usize,
    pub(crate) weekend: bool,
}

const fn local_seconds(at: Timestamp, utc_offset: Micros) -> i64 {
    at.plus(utc_offset).0.div_euclid(1_000_000)
}

/// The local day number since 1970-01-01.
pub(crate) const fn local_day(at: Timestamp, utc_offset: Micros) -> i64 {
    local_seconds(at, utc_offset).div_euclid(SECONDS_PER_DAY)
}

pub(crate) fn day_part(at: Timestamp, utc_offset: Micros) -> DayPart {
    let seconds = local_seconds(at, utc_offset);
    let hour = seconds.rem_euclid(SECONDS_PER_DAY) / 3_600;
    let weekday = (seconds.div_euclid(SECONDS_PER_DAY) + EPOCH_WEEKDAY).rem_euclid(7);
    DayPart {
        hour_bucket: usize::try_from(hour / HOURS_PER_BUCKET).unwrap_or(0),
        weekend: weekday >= SATURDAY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_parts_follow_the_local_clock() {
        let saturday_noon_utc = Timestamp::from_secs(1_764_374_400 + 12 * 3_600);
        let part = day_part(saturday_noon_utc, Micros::ZERO);
        assert_eq!(
            part,
            DayPart {
                hour_bucket: 3,
                weekend: true
            }
        );
        let sunday_one_am = day_part(saturday_noon_utc, Micros::from_secs(13 * 3_600));
        assert_eq!(
            sunday_one_am,
            DayPart {
                hour_bucket: 0,
                weekend: true
            }
        );
        let monday = day_part(
            saturday_noon_utc.plus(Micros::from_secs(2 * 86_400)),
            Micros::ZERO,
        );
        assert!(!monday.weekend);
    }

    #[test]
    fn local_days_change_at_local_midnight() {
        let before = Timestamp::from_secs(86_400 - 1);
        assert_eq!(local_day(before, Micros::ZERO), 0);
        assert_eq!(local_day(before, Micros::from_secs(1)), 1);
    }
}
