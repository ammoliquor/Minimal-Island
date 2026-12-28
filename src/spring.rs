//! A slightly under-damped spring for the island's size: quick, with a small settle.

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring {
    pub fn new(v: f32) -> Self {
        Self { value: v, velocity: 0.0, target: v }
    }

    pub fn step(&mut self, dt: f32) {
        const K: f32 = 420.0;
        let c = 2.0 * K.sqrt() * 0.8;
        let mut t = dt.clamp(0.0, 0.05);
        while t > 0.0 {
            let h = t.min(1.0 / 240.0);
            let a = K * (self.target - self.value) - c * self.velocity;
            self.velocity += a * h;
            self.value += self.velocity * h;
            t -= h;
        }
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn settled(&self) -> bool {
        (self.target - self.value).abs() < 0.25 && self.velocity.abs() < 2.0
    }
}
