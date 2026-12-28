//! Disjoint sets (union-find): which things belong together, joined pair by
//! pair. Shells of a mesh, regions of a layer, and spaces across layers are
//! all found with it.

/// Sets over the numbers `0..n`, each number in its own set at first.
#[derive(Debug, Clone, Default)]
pub struct DisjointSets {
    parent: Vec<u32>,
}

impl DisjointSets {
    pub fn new(n: usize) -> Self {
        Self {
            parent: (0..n as u32).collect(),
        }
    }

    /// Add the next number, in a set of its own.
    pub fn add(&mut self) -> u32 {
        let x = self.parent.len() as u32;
        self.parent.push(x);
        x
    }

    /// The number that stands for `x`'s set.
    pub fn find(&mut self, mut x: u32) -> u32 {
        while self.parent[x as usize] != x {
            let up = self.parent[self.parent[x as usize] as usize];
            self.parent[x as usize] = up;
            x = up;
        }
        x
    }

    /// Put `a`'s set into `b`'s, whose representative stays.
    pub fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        self.parent[a as usize] = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_numbers_share_a_set_and_keep_the_second_ones_root() {
        let mut s = DisjointSets::new(6);
        s.join(0, 1);
        s.join(2, 3);
        assert_eq!(s.find(0), 1);
        assert_ne!(s.find(0), s.find(2));
        s.join(0, 2);
        assert_eq!((s.find(0), s.find(1), s.find(2)), (3, 3, 3));
        assert_eq!(s.find(5), 5);
        s.join(4, 4);
        assert_eq!(s.find(4), 4);
        assert_eq!((s.add(), s.find(6)), (6, 6));
    }
}
