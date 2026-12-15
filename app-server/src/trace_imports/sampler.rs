use rand::{RngExt, SeedableRng, rngs::StdRng};

/// A uniform sample of at most `capacity` items from a stream of unknown
/// length (Algorithm R): every item offered so far is in the sample with
/// equal probability.
pub struct Reservoir<T> {
    capacity: usize,
    seen: usize,
    items: Vec<T>,
    rng: StdRng,
}

impl<T> Reservoir<T> {
    pub fn new(capacity: usize) -> Self {
        Self::with_rng(capacity, StdRng::from_rng(&mut rand::rng()))
    }

    fn with_rng(capacity: usize, rng: StdRng) -> Self {
        Self {
            capacity,
            seen: 0,
            items: Vec::with_capacity(capacity.min(4096)),
            rng,
        }
    }

    pub fn offer(&mut self, item: T) {
        self.seen += 1;
        if self.items.len() < self.capacity {
            self.items.push(item);
            return;
        }
        let slot = self.rng.random_range(0..self.seen);
        if slot < self.capacity {
            self.items[slot] = item;
        }
    }

    pub fn seen(&self) -> usize {
        self.seen
    }

    pub fn into_items(self) -> Vec<T> {
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_everything_under_capacity() {
        let mut reservoir = Reservoir::new(10);
        for i in 0..4 {
            reservoir.offer(i);
        }
        assert_eq!(reservoir.seen(), 4);
        assert_eq!(reservoir.into_items(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn caps_at_capacity_without_duplicates() {
        let mut reservoir = Reservoir::new(5);
        for i in 0..1_000 {
            reservoir.offer(i);
        }
        let mut items = reservoir.into_items();
        items.sort();
        items.dedup();
        assert_eq!(items.len(), 5);
    }

    #[test]
    fn samples_uniformly() {
        // 20k draws of 10 from 100: each item is expected 2000 times.
        let mut counts = [0u32; 100];
        let mut rng = StdRng::seed_from_u64(7);
        for _ in 0..20_000 {
            let mut reservoir = Reservoir::with_rng(10, StdRng::from_rng(&mut rng));
            for i in 0..100 {
                reservoir.offer(i);
            }
            for i in reservoir.into_items() {
                counts[i] += 1;
            }
        }
        assert!(
            counts.iter().all(|&c| (1_700..=2_300).contains(&c)),
            "{counts:?}"
        );
    }
}
