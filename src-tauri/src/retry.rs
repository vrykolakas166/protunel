use std::time::Duration;

/// 2s, 4s, 8s, 16s, then a flat 30s — a blip barely registers, an overnight
/// outage isn't hammered.
pub(crate) fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt.clamp(1, 5)).min(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_table() {
        let secs = |a| backoff(a).as_secs();
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 100].map(secs), [2, 2, 4, 8, 16, 30, 30, 30]);
    }
}
