//! Samples from the local game only. A slot identifies the HUD row in this
//! client session. It is not a network ID or a transport link number.
use std::{
    collections::HashMap,
    fmt,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct MotionLog(HashMap<i32, Instant>);

struct Sample {
    base: [i32; 9],
    counters: Option<[u32; 3]>,
}

fn counter(field: &str) -> Option<u32> {
    // At most seven decimal digits, without signs or other log text.
    if field.len() > 7 || !field.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    field.parse().ok()
}

fn parse<'a>(mut fields: impl Iterator<Item = &'a str>) -> Option<Sample> {
    let mut sample = [0; 9];
    const RANGES: [(i32, i32); 9] = [
        (0, 65535),
        (-1, 1000),
        (-1, 3600000),
        (-1, 3600000),
        (-1, 10000),
        (-1, 3600000),
        (-1, 1),
        (0, 1),
        (1, 3600000),
    ];
    for (field, (lo, hi)) in sample.iter_mut().zip(RANGES) {
        let v = fields.next()?;
        if v.len() > 7 {
            return None;
        }
        *field = v.parse().ok()?;
        if !(lo..=hi).contains(field) {
            return None;
        }
    }
    let counters = if let Some(casts) = fields.next() {
        let values = [
            counter(casts)?,
            counter(fields.next()?)?,
            counter(fields.next()?)?,
        ];
        if fields.next().is_some() {
            return None;
        }
        Some(values)
    } else {
        None
    };
    Some(Sample {
        base: sample,
        counters,
    })
}

impl fmt::Display for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [
            slot,
            fps,
            fps_age_ms,
            position_age_ms,
            positions_hz,
            max_gap_ms,
            moving,
            dc,
            sample_ms,
        ] = self.base;
        write!(
            f,
            "slot={slot} fps={fps} fps_age_ms={fps_age_ms} position_age_ms={position_age_ms} positions_hz={positions_hz} max_gap_ms={max_gap_ms} moving={moving} dc={dc} sample_ms={sample_ms}"
        )?;
        if let Some([casts, projectiles, peak_projectiles]) = self.counters {
            write!(
                f,
                " casts={casts} projectiles={projectiles} peak_projectiles={peak_projectiles}"
            )?;
        }
        Ok(())
    }
}

impl MotionLog {
    pub(super) fn record<'a>(&mut self, fields: impl Iterator<Item = &'a str>, now: Instant) {
        let Some(sample) = parse(fields) else {
            return;
        };
        let slot = sample.base[0];
        if self
            .0
            .get(&slot)
            .is_some_and(|last| now.duration_since(*last) < Duration::from_secs(4))
        {
            return;
        }
        if self.0.len() >= 256 {
            self.0
                .retain(|_, last| now.duration_since(*last) < Duration::from_secs(4));
            if self.0.len() >= 256 {
                return;
            }
        }
        self.0.insert(slot, now);
        tracing::info!(target: "foxy_motion", "{sample}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_extended_samples_share_the_exact_prefix() {
        let base = "0 60 0 -1 -1 -1 -1 0 5000";
        let prefix = "slot=0 fps=60 fps_age_ms=0 position_age_ms=-1 positions_hz=-1 max_gap_ms=-1 moving=-1 dc=0 sample_ms=5000";
        assert_eq!(
            parse(base.split_ascii_whitespace()).unwrap().to_string(),
            prefix
        );
        for (fields, suffix) in [
            ("0 0 0", " casts=0 projectiles=0 peak_projectiles=0"),
            (
                "17 123 9999999",
                " casts=17 projectiles=123 peak_projectiles=9999999",
            ),
        ] {
            let line = format!("{base} {fields}");
            let sample = parse(line.split_ascii_whitespace()).unwrap();
            assert_eq!(sample.to_string(), format!("{prefix}{suffix}"));
        }
    }

    #[test]
    fn invalid_tail_is_rejected_before_claiming_the_slot() {
        let mut log = MotionLog::default();
        let now = Instant::now();
        let base = "1 37 200 15 37 50 1 0 5011";
        for bad in [
            "1",
            "1 2",
            "1 2 3 4",
            "1 2 3 id",
            "1 2 casts=3",
            "0 +1 0",
            "-1 2 3",
            "0 0 -0",
            "1 2 3.5",
            "10000000 0 0",
            "0 00000000 0",
            "0 0 10000000",
        ] {
            log.record(format!("{base} {bad}").split_ascii_whitespace(), now);
            assert!(log.0.is_empty(), "accepted {bad}");
        }
        let extended = format!("{base} 3 22 17");
        log.record(extended.split_ascii_whitespace(), now);
        log.record(base.split_ascii_whitespace(), now + Duration::from_secs(3));
        assert_eq!(log.0[&1], now);
        let later = now + Duration::from_secs(4);
        log.record(base.split_ascii_whitespace(), later);
        log.record(
            extended.split_ascii_whitespace(),
            later + Duration::from_secs(1),
        );
        assert_eq!(log.0[&1], later);
    }

    #[test]
    fn bounded_numeric_fields_only() {
        for bad in [
            "",
            "0 60 0 -1 -1 -1 -1 0 0",
            "1 60 0 0 0 1 1 0 5000 id",
            "1 60 0 0 0 1 2 0 5000",
            "99999 0 1 2 3 4 0 0 5000",
            "1 60 0 0 0 1 1 0 text",
        ] {
            assert!(parse(bad.split_ascii_whitespace()).is_none());
        }
        let mut log = MotionLog::default();
        let now = Instant::now();
        let local = "0 60 0 -1 -1 -1 -1 0 5000";
        log.record(local.split_ascii_whitespace(), now);
        log.record(local.split_ascii_whitespace(), now + Duration::from_secs(2));
        assert_eq!(log.0[&0], now);
        for n in 1..300 {
            log.record(
                format!("{n} 37 200 15 37 50 1 0 5011").split_ascii_whitespace(),
                now,
            );
        }
        assert_eq!(log.0.len(), 256);
        let later = now + Duration::from_secs(5);
        log.record(local.split_ascii_whitespace(), later);
        assert_eq!(log.0[&0], later);
    }
}
