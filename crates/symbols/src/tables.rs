use std::sync::Arc;

/// Declaration metadata is exclusively writable until publication.
#[derive(Debug, Clone, PartialEq)]
pub struct Declarations<T> {
    data: Arc<T>,
    frozen: bool,
}
impl<T> Declarations<T> {
    pub fn new(data: T) -> Self {
        Self {
            data: Arc::new(data),
            frozen: false,
        }
    }
    pub fn edit(&mut self) -> &mut T {
        assert!(!self.frozen, "cannot modify frozen declaration metadata");
        Arc::get_mut(&mut self.data).expect("exclusive declaration phase")
    }
    pub fn freeze(&mut self) {
        self.edit();
        self.frozen = true;
    }
}
impl<T> std::ops::Deref for Declarations<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.data
    }
}
