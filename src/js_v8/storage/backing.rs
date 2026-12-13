use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::js_v8::registry::NodeRegistry;

use super::origin_key;
use super::store::{MAX_ORIGIN_STORAGE_BYTES, StorageError, StorageStore, check_quota};

#[derive(Clone)]
pub(super) enum StorageBacking {
    Local {
        registry: Rc<NodeRegistry>,
        fallback: Rc<RefCell<BTreeMap<String, String>>>,
        store: Arc<StorageStore>,
    },
    Session(Rc<RefCell<BTreeMap<String, String>>>),
}

impl StorageBacking {
    fn current_origin(&self) -> Option<String> {
        match self {
            Self::Local { registry, .. } => origin_key(&registry.url.borrow()),
            Self::Session(_) => None,
        }
    }

    pub(super) fn get_item(&self, key: &str) -> Option<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.get_item(&origin, key),
                None => fallback.borrow().get(key).cloned(),
            },
            Self::Session(map) => map.borrow().get(key).cloned(),
        }
    }

    pub(super) fn set_item(&self, key: String, value: String) -> Result<(), StorageError> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.set_item(&origin, key, value),
                None => {
                    let mut map = fallback.borrow_mut();
                    check_quota(&map, &key, &value, MAX_ORIGIN_STORAGE_BYTES)?;
                    map.insert(key, value);
                    Ok(())
                }
            },
            Self::Session(map) => {
                let mut map = map.borrow_mut();
                check_quota(&map, &key, &value, MAX_ORIGIN_STORAGE_BYTES)?;
                map.insert(key, value);
                Ok(())
            }
        }
    }

    pub(super) fn remove_item(&self, key: &str) {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.remove_item(&origin, key),
                None => {
                    fallback.borrow_mut().remove(key);
                }
            },
            Self::Session(map) => {
                map.borrow_mut().remove(key);
            }
        }
    }

    pub(super) fn clear(&self) {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.clear(&origin),
                None => fallback.borrow_mut().clear(),
            },
            Self::Session(map) => map.borrow_mut().clear(),
        }
    }

    pub(super) fn key(&self, index: usize) -> Option<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.key(&origin, index),
                None => fallback.borrow().keys().nth(index).cloned(),
            },
            Self::Session(map) => map.borrow().keys().nth(index).cloned(),
        }
    }

    pub(super) fn keys(&self) -> Vec<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.keys(&origin),
                None => fallback.borrow().keys().cloned().collect(),
            },
            Self::Session(map) => map.borrow().keys().cloned().collect(),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.len(&origin),
                None => fallback.borrow().len(),
            },
            Self::Session(map) => map.borrow().len(),
        }
    }
}
