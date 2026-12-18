//! Desktop-side review annotations for source files, documents, and Git diffs (RM-008).
//! Annotations stay in client memory and can be attached to any conversation's composer
//! as unified context references (RM-009).

use crate::drafts::{ContextReference, ReferenceSource};

/// A single review annotation pinned to a file or diff excerpt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewAnnotation {
    pub id: u64,
    pub project_root: String,
    pub path: String,
    /// 1-based inclusive line range, when known.
    pub lines: Option<(usize, usize)>,
    pub is_diff: bool,
    pub excerpt: String,
    pub comment: String,
}

impl ReviewAnnotation {
    /// Converts this review annotation into a composer context reference.
    pub fn to_reference(&self) -> ContextReference {
        ContextReference {
            id: 0,
            source: ReferenceSource::Annotation {
                annotation_id: self.id,
                project_root: self.project_root.clone(),
                path: self.path.clone(),
                lines: self.lines,
                is_diff: self.is_diff,
            },
            excerpt: self.excerpt.clone(),
            comment: Some(self.comment.clone()),
        }
    }
}

/// Collection of saved review annotations in the desktop window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Annotations {
    items: Vec<ReviewAnnotation>,
    next_id: u64,
}

impl Annotations {
    pub fn items(&self) -> &[ReviewAnnotation] {
        &self.items
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn get(&self, id: u64) -> Option<&ReviewAnnotation> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn add(
        &mut self,
        project_root: String,
        path: String,
        lines: Option<(usize, usize)>,
        is_diff: bool,
        excerpt: String,
        comment: String,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(ReviewAnnotation {
            id,
            project_root,
            path,
            lines,
            is_diff,
            excerpt,
            comment,
        });
        id
    }

    pub fn update(&mut self, id: u64, comment: String) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        item.comment = comment;
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    pub fn for_file<'a>(
        &'a self,
        project_root: &'a str,
        path: &'a str,
    ) -> impl Iterator<Item = &'a ReviewAnnotation> {
        self.items
            .iter()
            .filter(move |item| item.project_root == project_root && item.path == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_crud_and_reference_conversion() {
        let mut store = Annotations::default();
        assert!(store.is_empty());

        let first = store.add(
            "/repo".into(),
            "src/main.rs".into(),
            Some((10, 14)),
            false,
            "fn main() {}".into(),
            "Handle error explicitly".into(),
        );
        let second = store.add(
            "/repo".into(),
            "src/lib.rs".into(),
            Some((3, 3)),
            true,
            "+let x = 1;".into(),
            "Rename variable".into(),
        );
        assert_eq!(store.len(), 2);
        assert_eq!(store.for_file("/repo", "src/main.rs").count(), 1);

        assert!(store.update(first, "Return Result instead".into()));
        let reference = store.get(first).unwrap().to_reference();
        assert_eq!(reference.comment.as_deref(), Some("Return Result instead"));
        assert!(matches!(
            reference.source,
            ReferenceSource::Annotation {
                annotation_id,
                lines: Some((10, 14)),
                is_diff: false,
                ..
            } if annotation_id == first
        ));

        assert!(store.remove(second));
        assert_eq!(store.len(), 1);
        assert!(!store.remove(second));
    }
}
