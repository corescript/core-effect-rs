use std::any::Any;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

type Entries = HashMap<Cow<'static, str>, Arc<dyn Any + Send + Sync>>;

/// The services and references a fiber runs with, keyed by stable string identifiers such as
/// `"shop/CartStore"` or `"effect/Clock"`.
///
/// A context is a persistent map: cloning is cheap, and [`Context::insert`] and
/// [`Context::merge`] return a new context without changing the original, so a fiber that
/// provides a service never changes what its parent or siblings see.
///
/// ```
/// use std::sync::Arc;
/// use effect_rt::Context;
///
/// let base = Context::empty();
/// let with_store = base.insert("shop/CartStore", Arc::new(String::from("memory")));
///
/// assert!(base.get("shop/CartStore").is_none());
/// assert_eq!(with_store.get_as::<String>("shop/CartStore").as_deref().map(String::as_str), Some("memory"));
/// ```
#[derive(Clone, Default)]
pub struct Context {
    entries: Arc<Entries>,
}

impl Context {
    /// A context with no entries.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// The entry under `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Arc<dyn Any + Send + Sync>> {
        self.entries.get(key)
    }

    /// The entry under `key`, if it is a `T`.
    #[must_use]
    pub fn get_as<T: Any + Send + Sync>(&self, key: &str) -> Option<Arc<T>> {
        self.get(key).cloned().and_then(|entry| entry.downcast::<T>().ok())
    }

    /// Whether the context has an entry under `key`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// The number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the context has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A context with `value` under `key`, replacing any earlier entry.
    #[must_use]
    pub fn insert(
        &self,
        key: impl Into<Cow<'static, str>>,
        value: Arc<dyn Any + Send + Sync>,
    ) -> Self {
        let mut entries = Arc::clone(&self.entries);
        Arc::make_mut(&mut entries).insert(key.into(), value);
        Self { entries }
    }

    /// A context with every entry of `self` and of `other`; `other` wins where both have a key.
    #[must_use]
    pub fn merge(&self, other: &Self) -> Self {
        if other.is_empty() {
            return self.clone();
        }
        if self.is_empty() {
            return other.clone();
        }
        let mut entries = Arc::clone(&self.entries);
        let target = Arc::make_mut(&mut entries);
        for (key, value) in other.entries.iter() {
            target.insert(key.clone(), Arc::clone(value));
        }
        Self { entries }
    }

    /// The keys present, in no particular order.
    #[must_use = "the iterator is lazy and does nothing unless consumed"]
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(|key| &**key)
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut keys: Vec<&str> = self.keys().collect();
        keys.sort_unstable();
        f.debug_struct("Context").field("keys", &keys).finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::Context;

    #[test]
    fn merge_prefers_the_right_hand_entries() {
        let left = Context::empty().insert("a", Arc::new(1_u8)).insert("b", Arc::new(2_u8));
        let right = Context::empty().insert("b", Arc::new(3_u8));
        let merged = left.merge(&right);

        assert_eq!(merged.get_as::<u8>("a").as_deref(), Some(&1));
        assert_eq!(merged.get_as::<u8>("b").as_deref(), Some(&3));
        assert_eq!(left.get_as::<u8>("b").as_deref(), Some(&2));
    }

    #[test]
    fn typed_lookups_ignore_entries_of_another_type() {
        let context = Context::empty().insert("a", Arc::new(1_u8));
        assert!(context.get_as::<String>("a").is_none());
        assert!(context.contains("a"));
    }
}
