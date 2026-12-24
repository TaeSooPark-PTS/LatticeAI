//! The scene as the add-on describes it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub name: String,
    pub kind: String,
    pub parent: Option<String>,
    pub collections: Vec<String>,
    pub location: [f64; 3],
    /// Degrees.
    pub rotation: [f64; 3],
    pub scale: [f64; 3],
    pub size: [f64; 3],
    pub selected: bool,
    pub visible: bool,
    pub materials: Vec<String>,
    pub vertices: u64,
    pub faces: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    /// Changes with everything else in here.
    pub revision: String,
    pub file: String,
    pub scene: String,
    pub frame: i64,
    pub first_frame: i64,
    pub last_frame: i64,
    pub mode: String,
    pub active: Option<String>,
    pub camera: Option<String>,
    pub objects: Vec<Object>,
    /// Objects that a very large scene has beyond the listed ones.
    pub left_out: u64,
}

/// What became different between two looks at a scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub revision: String,
    pub selected: Vec<String>,
    pub active: Option<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Changed in another way than by being selected.
    pub changed: Vec<String>,
}

impl Scene {
    pub fn selected(&self) -> Vec<String> {
        let selected = self.objects.iter().filter(|object| object.selected);
        selected.map(|object| object.name.clone()).collect()
    }

    pub fn since(&self, before: &Self) -> Difference {
        let by_name = |scene: &Self| -> BTreeMap<String, Object> {
            let objects = scene.objects.iter().cloned();
            objects
                .map(|mut object| {
                    object.selected = false;
                    (object.name.clone(), object)
                })
                .collect()
        };
        let (old, new) = (by_name(before), by_name(self));
        let missing = |from: &BTreeMap<String, Object>, other: &BTreeMap<String, Object>| {
            let names = from.keys().filter(|name| !other.contains_key(*name));
            names.cloned().collect()
        };
        Difference {
            revision: self.revision.clone(),
            selected: self.selected(),
            active: self.active.clone(),
            added: missing(&new, &old),
            removed: missing(&old, &new),
            changed: new
                .iter()
                .filter(|(name, object)| old.get(*name).is_some_and(|old| old != *object))
                .map(|(name, _)| name.clone())
                .collect(),
        }
    }
}
