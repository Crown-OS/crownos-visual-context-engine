use context_protocol::{TimeRange, TimeSelector, Timestamp};
use crownos_ipc::RemoteError;
use jiff::tz::TimeZone;

pub(crate) fn resolve(selector: TimeSelector) -> Result<TimeRange, RemoteError> {
    let now = Timestamp::now();
    let invalid = || {
        RemoteError::new(
            RemoteError::HANDLER,
            "invalid time range or local time zone",
        )
    };
    let range = match selector {
        TimeSelector::Today | TimeSelector::Yesterday => calendar(
            selector,
            now,
            &TimeZone::try_system().map_err(|_| invalid())?,
        )
        .map_err(|_| invalid())?,
        TimeSelector::Between(range) => range,
        TimeSelector::LastDays(count) if i64::from(count).checked_mul(86_400_000_000).is_none() => {
            return Err(invalid());
        }
        TimeSelector::LastHours(count) if i64::from(count).checked_mul(3_600_000_000).is_none() => {
            return Err(invalid());
        }
        TimeSelector::LastDays(_) | TimeSelector::LastHours(_) | TimeSelector::LastMinutes(_) => {
            selector.resolve(now, context_core::Micros::ZERO)
        }
    };
    if range.start >= range.end {
        return Err(invalid());
    }
    Ok(range)
}

fn calendar(
    selector: TimeSelector,
    now: Timestamp,
    zone: &TimeZone,
) -> Result<TimeRange, jiff::Error> {
    let date = jiff::Timestamp::from_microsecond(now.0)?
        .to_zoned(zone.clone())
        .date();
    let midnight = |day: jiff::civil::Date| {
        day.at(0, 0, 0, 0)
            .to_zoned(zone.clone())
            .map(|time| Timestamp(time.timestamp().as_microsecond()))
    };
    let start = midnight(date)?;
    if selector == TimeSelector::Yesterday {
        Ok(TimeRange::new(midnight(date.yesterday()?)?, start))
    } else {
        Ok(TimeRange::new(start, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_overflowing_windows_fail_closed() {
        assert!(resolve(TimeSelector::LastDays(u32::MAX)).is_err());
        assert!(resolve(TimeSelector::LastHours(u32::MAX)).is_err());
        assert!(resolve(TimeSelector::LastMinutes(0)).is_err());
    }

    #[test]
    fn local_boundaries_cover_dst_leap_day_and_new_year() -> Result<(), jiff::Error> {
        for (today, zone, yesterday, hours) in [
            (
                "2024-03-11T04:00:00Z",
                "America/New_York",
                "2024-03-10T05:00:00Z",
                23,
            ),
            (
                "2024-11-04T05:00:00Z",
                "America/New_York",
                "2024-11-03T04:00:00Z",
                25,
            ),
            (
                "2023-12-31T18:30:00Z",
                "Asia/Kolkata",
                "2023-12-30T18:30:00Z",
                24,
            ),
            ("2024-03-01T00:00:00Z", "UTC", "2024-02-29T00:00:00Z", 24),
        ] {
            let midnight = Timestamp(today.parse::<jiff::Timestamp>()?.as_microsecond());
            let now = Timestamp(midnight.0 + 1);
            let previous = calendar(TimeSelector::Yesterday, now, &TimeZone::get(zone)?)?;
            let current = calendar(TimeSelector::Today, now, &TimeZone::get(zone)?)?;
            assert_eq!(
                previous.start.0,
                yesterday.parse::<jiff::Timestamp>()?.as_microsecond()
            );
            assert_eq!(previous.duration().0, hours * 3_600_000_000);
            assert_eq!(previous.end, current.start);
            assert!(!previous.contains(midnight));
            assert!(current.contains(midnight));
        }
        Ok(())
    }
}
