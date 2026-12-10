//! Pure checks for a synchronous child workflow call; no worker or store is wired.

/// Depth is the number of parent-child call edges from the root run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Depth(u8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepthError {
    TooDeep,
}

impl Depth {
    pub fn new(depth: u8) -> Result<Self, DepthError> {
        if depth <= 5 {
            Ok(Self(depth))
        } else {
            Err(DepthError::TooDeep)
        }
    }

    pub fn child(self) -> Result<Self, DepthError> {
        Self::new(self.0 + 1)
    }

    pub fn value(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_depth_is_bounded_without_wrapping() {
        for value in 0..5 {
            assert_eq!(
                Depth::new(value).unwrap().child().unwrap().value(),
                value + 1
            );
        }
        assert_eq!(Depth::new(5).unwrap().child(), Err(DepthError::TooDeep));
        assert_eq!(Depth::new(u8::MAX), Err(DepthError::TooDeep));
    }
}
