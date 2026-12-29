//! Values kept on GObjects by name, as `ObjectExt::set_data` keeps them.
//! That one takes the reader's word for a value's type and for how long
//! it lasts, so it's unsafe. A [`Key`] has the type of what's kept by its
//! name, and what's read stays for as long as it's held.

use std::any::Any;
use std::marker::PhantomData;
use std::rc::Rc;

use gtk::glib::object::ObjectType;
use gtk::glib::thread_guard::ThreadGuard;
use gtk::prelude::*;

/// What's kept on an object by any `Key`. The guard has a value that isn't
/// `Send` stay on its thread, though some objects may go to others.
type Kept = ThreadGuard<Rc<dyn Any>>;

/// The name of a value of type `T` that objects can keep.
pub struct Key<T: 'static> {
    name: &'static str,
    kind: PhantomData<fn() -> T>,
}

impl<T: 'static> Key<T> {
    /// `name` begins with `insulr-`, as libraries keep values of their own
    /// on objects, which aren't to be read as one of these. The names of
    /// constants are checked as they compile.
    pub const fn new(name: &'static str) -> Key<T> {
        assert!(matches!(name.as_bytes(), [b'i', b'n', b's', b'u', b'l', b'r', b'-', ..]));
        Key { name, kind: PhantomData }
    }

    /// Keeps `value` on `object`, in place of what it kept by this name.
    pub fn set(&self, object: &impl ObjectType, value: T) {
        let kept: Kept = ThreadGuard::new(Rc::new(value));
        // SAFETY: only this module keeps values by names that begin as
        // `new` has them, and each is a `Kept`.
        unsafe { object.set_data(self.name, kept) };
    }

    /// The value `object` keeps, shared with it.
    pub fn shared(&self, object: &impl ObjectType) -> Option<Rc<T>> {
        // SAFETY: a `Kept`, as `set` says, which nothing replaces while
        // it's cloned.
        let kept = unsafe { object.data::<Kept>(self.name)?.as_ref() }.get_ref().clone();
        kept.downcast().ok()
    }

    /// A copy of the value `object` keeps.
    pub fn get(&self, object: &impl ObjectType) -> Option<T>
    where
        T: Clone,
    {
        self.shared(object).map(|value| (*value).clone())
    }

    /// Whether `object` keeps a value.
    pub fn is_set(&self, object: &impl ObjectType) -> bool {
        self.shared(object).is_some()
    }

    /// Takes the value off `object`. `None` when it kept none, or while
    /// something still holds what `shared` gave it.
    pub fn take(&self, object: &impl ObjectType) -> Option<T> {
        // SAFETY: a `Kept`, as `set` says.
        let kept = unsafe { object.steal_data::<Kept>(self.name) }?.into_inner();
        Rc::into_inner(kept.downcast().ok()?)
    }

    /// Has `object` keep nothing by this name.
    pub fn remove(&self, object: &impl ObjectType) {
        drop(self.take(object));
    }
}

/// Keeps `value` for as long as `object` lasts, for what nothing asks the
/// object for again.
pub fn keep<T: 'static>(object: &impl ObjectType, name: &'static str, value: T) {
    Key::new(name).set(object, value);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gtk::glib;

    use super::*;

    const NAME: Key<String> = Key::new("insulr-test-name");
    /// The same name, for another type.
    const NUMBER: Key<u64> = Key::new("insulr-test-name");

    fn object() -> glib::Object {
        glib::Object::new()
    }

    #[test]
    fn an_object_keeps_a_value_until_its_taken() {
        let object = object();
        assert_eq!(NAME.get(&object), None);
        NAME.set(&object, "one".into());
        NAME.set(&object, "two".into());
        assert!(NAME.is_set(&object));
        assert_eq!(NAME.get(&object).as_deref(), Some("two"));
        assert_eq!(NAME.take(&object).as_deref(), Some("two"));
        assert!(!NAME.is_set(&object));
    }

    #[test]
    fn a_value_of_another_type_isnt_read() {
        let object = object();
        NAME.set(&object, "one".into());
        assert_eq!(NUMBER.get(&object), None);
        assert_eq!(NAME.get(&object).as_deref(), Some("one"));
    }

    // Two would each undo what the other keeps on the same object.
    #[test]
    fn no_two_keys_have_the_same_name() {
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        let mut names = std::collections::HashMap::new();
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else if !path.ends_with("data.rs") {
                    for rest in std::fs::read_to_string(&path).unwrap().split("Key::new(\"").skip(1) {
                        let name = rest.split('"').next().unwrap().to_string();
                        if let Some(other) = names.insert(name.clone(), path.clone()) {
                            panic!("{name} is in {} and {}", other.display(), path.display());
                        }
                    }
                }
            }
        }
        assert!(names.len() > 50);
    }

    // Reading one can run code that replaces it.
    #[test]
    fn a_value_outlasts_its_place_while_its_held() {
        let object = object();
        NAME.set(&object, "one".into());
        let held = NAME.shared(&object).unwrap();
        NAME.set(&object, "two".into());
        NAME.remove(&object);
        assert_eq!(*held, "one");
    }

    #[test]
    fn a_kept_value_goes_with_its_object() {
        struct Says(Rc<Cell<bool>>);
        impl Drop for Says {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let gone = Rc::new(Cell::new(false));
        let object = object();
        keep(&object, "insulr-test-kept", Says(gone.clone()));
        assert!(!gone.get());
        drop(object);
        assert!(gone.get());
    }
}
