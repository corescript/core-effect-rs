use std::any::{Any, type_name};
use std::fmt;
use std::sync::Arc;

use crate::defect::{Defect, TypeMismatchDefect};

/// A type-erased value flowing through the runtime.
///
/// An owned value ([`RawValue::owned`]) can be moved out once, so non-`Clone` resources such as
/// files and sockets travel through effects unchanged. A shared value ([`RawValue::shared`]) is
/// reference counted; moving it out clones it unless this is the last reference.
///
/// Every value remembers the name of its type, so a failed downcast reports both types.
///
/// ```
/// use effect_rt::RawValue;
///
/// let value = RawValue::owned(String::from("cart-42"));
/// assert_eq!(value.take::<String>().ok().as_deref(), Some("cart-42"));
///
/// let mismatch = RawValue::owned(7_u32).take::<String>().unwrap_err();
/// assert!(mismatch.message().contains("u32"));
/// ```
pub struct RawValue {
    repr: Repr,
    type_name: &'static str,
}

type SharedAny = Arc<dyn Any + Send + Sync>;

enum Repr {
    Owned(Box<dyn Any + Send>),
    // The value, and how to move it out of its `Arc` when this is the last reference; the
    // function is specialized for the stored type when the value is created.
    Shared(SharedAny, fn(SharedAny) -> Result<Box<dyn Any + Send>, SharedAny>),
}

fn unwrap_shared<T: Any + Send + Sync>(value: SharedAny) -> Result<Box<dyn Any + Send>, SharedAny> {
    match value.downcast::<T>() {
        Ok(typed) => Arc::try_unwrap(typed)
            .map(|owned| Box::new(owned) as Box<dyn Any + Send>)
            .map_err(|typed| typed as SharedAny),
        Err(other) => Err(other),
    }
}

impl RawValue {
    /// A value moved out at most once.
    #[must_use]
    pub fn owned<T: Any + Send>(value: T) -> Self {
        Self { repr: Repr::Owned(Box::new(value)), type_name: type_name::<T>() }
    }

    /// A reference-counted value; moving it out clones it unless this is the last reference.
    #[must_use]
    pub fn shared<T: Any + Send + Sync>(value: Arc<T>) -> Self {
        Self { repr: Repr::Shared(value, unwrap_shared::<T>), type_name: type_name::<T>() }
    }

    /// The value of `()`.
    #[must_use]
    pub fn unit() -> Self {
        Self::owned(())
    }

    /// The name of the value's type.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// Whether the value is a `T`.
    #[must_use]
    pub fn is<T: Any>(&self) -> bool {
        match &self.repr {
            Repr::Owned(value) => value.is::<T>(),
            Repr::Shared(value, _) => value.is::<T>(),
        }
    }

    /// Borrows the value as a `T`.
    #[must_use]
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        match &self.repr {
            Repr::Owned(value) => value.downcast_ref(),
            Repr::Shared(value, _) => value.downcast_ref(),
        }
    }

    /// Moves the value out as a `T`.
    ///
    /// # Errors
    ///
    /// Returns a [`TypeMismatchDefect`] defect when the value is not a `T`, and a defect when the
    /// value is shared with another owner and so cannot be moved; use [`RawValue::take_cloned`]
    /// for shared values.
    pub fn take<T: Any>(self) -> Result<T, Defect> {
        let actual = self.type_name;
        if !self.is::<T>() {
            return Err(mismatch::<T>(actual));
        }
        let owned = match self.repr {
            Repr::Owned(value) => value,
            Repr::Shared(value, unwrap) => unwrap(value).map_err(|_| {
                Defect::new(format!(
                    "a shared `{actual}` cannot be moved out while other owners hold it"
                ))
            })?,
        };
        owned.downcast::<T>().map(|value| *value).map_err(|_| mismatch::<T>(actual))
    }

    /// Moves the value out as a `T`, cloning it when it is shared with another owner.
    ///
    /// # Errors
    ///
    /// Returns a [`TypeMismatchDefect`] defect when the value is not a `T`.
    pub fn take_cloned<T: Any + Clone>(self) -> Result<T, Defect> {
        let actual = self.type_name;
        let owned = match self.repr {
            Repr::Owned(value) => value,
            Repr::Shared(value, unwrap) => match unwrap(value) {
                Ok(owned) => owned,
                Err(shared) => {
                    return shared
                        .downcast_ref::<T>()
                        .cloned()
                        .ok_or_else(|| mismatch::<T>(actual));
                }
            },
        };
        owned.downcast::<T>().map(|value| *value).map_err(|_| mismatch::<T>(actual))
    }
}

fn mismatch<T>(actual: &'static str) -> Defect {
    Defect::with_payload(TypeMismatchDefect::new(type_name::<T>(), actual))
}

impl fmt::Debug for RawValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.repr {
            Repr::Owned(_) => "owned",
            Repr::Shared(..) => "shared",
        };
        f.debug_struct("RawValue").field("type", &self.type_name).field("kind", &kind).finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RawValue;
    use crate::defect::TypeMismatchDefect;

    #[test]
    fn owned_values_move_out_without_clone() {
        struct Resource(u8);
        let value = RawValue::owned(Resource(3));

        assert!(value.is::<Resource>());
        assert_eq!(value.take::<Resource>().map(|resource| resource.0).ok(), Some(3));
    }

    #[test]
    fn mismatched_downcasts_name_both_types() {
        let defect = RawValue::owned(1_i64).take::<u8>().unwrap_err();
        let mismatch = defect.payload::<TypeMismatchDefect>().copied();

        assert_eq!(mismatch, Some(TypeMismatchDefect::new("u8", "i64")));
    }

    #[test]
    fn shared_values_move_only_from_their_last_owner() {
        let shared = Arc::new(String::from("cart"));
        let held_elsewhere = RawValue::shared(Arc::clone(&shared)).take::<String>();
        assert!(held_elsewhere.is_err());

        let cloned = RawValue::shared(Arc::clone(&shared)).take_cloned::<String>();
        assert_eq!(cloned.ok().as_deref(), Some("cart"));

        drop(shared);
        let unique = RawValue::shared(Arc::new(5_u8)).take::<u8>();
        assert_eq!(unique.ok(), Some(5));
    }
}
