use std::time::Duration;

pub fn transcript() -> Vec<String> {
    (0..90 * 60)
        .step_by(3)
        .map(|s| {
            let text = if s % 6 == 0 {
                "Micro · Gardons le traitement en continu."
            } else {
                "Sortie · Quel seuil mémoire pour PDF ?"
            };
            format!("{:02}:{:02}  {text}", s / 60, s % 60)
        })
        .collect()
}

#[derive(Default)]
pub struct Timings {
    sorted: Vec<Duration>,
}

impl Timings {
    pub fn record(&mut self, time: Duration) {
        // Une série bornée par scénario, sans conserver les frappes.
        if self.sorted.len() < 2000 {
            let index = self.sorted.partition_point(|&d| d < time);
            self.sorted.insert(index, time);
        }
    }

    pub fn count(&self) -> usize {
        self.sorted.len()
    }

    pub fn p95(&self) -> Option<Duration> {
        self.percentile(95)
    }

    /// Rang supérieur (nearest rank), comme pour le p95.
    pub fn percentile(&self, pct: usize) -> Option<Duration> {
        let rank = (self.count() * pct).div_ceil(100);
        self.sorted.get(rank.checked_sub(1)?).copied()
    }

    pub fn max(&self) -> Option<Duration> {
        self.sorted.last().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_ninety_minutes_in_three_second_rows() {
        let rows = transcript();
        assert_eq!(rows.len(), 1800);
        assert!(rows[0].starts_with("00:00  Micro"));
        assert!(rows[1799].starts_with("89:57  Sortie"));
    }

    #[test]
    fn percentile_uses_nearest_rank_on_unordered_samples() {
        let mut times = Timings::default();
        assert_eq!(times.p95(), None);
        for ms in (1..=20).rev() {
            times.record(Duration::from_millis(ms));
        }
        assert_eq!(times.p95(), Some(Duration::from_millis(19)));
        times.record(Duration::from_millis(50));
        assert_eq!(times.p95(), Some(Duration::from_millis(20)));
    }
}
