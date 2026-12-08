//! Document model with layers and transactional undo/redo.

use crate::geom::{BBox, Shape};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    /// AutoCAD Color Index (1..=255).
    pub color: u8,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub id: u32,
    pub layer: usize,
    /// AutoCAD Color Index 1..=255, or 0 for "by layer".
    pub color: u8,
    pub shape: Shape,
    /// Optional unique name (`#name` selects it); survives save, reload and renumbering.
    pub name: Option<String>,
}

type Change = (u32, Option<Entity>, Option<Entity>);

struct Rec {
    changes: Vec<Change>,
    lb: Vec<Layer>,
    la: Vec<Layer>,
    cb: usize,
    ca: usize,
    colb: u8,
    cola: u8,
    nb: u32,
    na: u32,
}

impl Rec {
    /// Undoing it would change nothing.
    fn is_noop(&self) -> bool {
        self.changes.is_empty() && self.lb == self.la && self.cb == self.ca && self.colb == self.cola
    }
}

struct Tx {
    touched: BTreeMap<u32, Option<Entity>>,
    layers: Vec<Layer>,
    cur: usize,
    color: u8,
    next_id: u32,
    /// `#$` when the step began: a failed statement leaves it as it was.
    last_new: Vec<u32>,
    /// The drawing matched its file when the step began.
    clean: bool,
}

/// A savepoint from [`Doc::mark`]. Hand it to [`Doc::squash_since`] to keep
/// everything done since as one undo step, or to [`Doc::discard_since`] to
/// take it all back; either way the redo history and the saved/unsaved
/// state come back if the batch leaves the drawing as it was.
pub struct Mark {
    undo: usize,
    redo: Vec<Rec>,
    next_id: u32,
    clean: bool,
}

pub struct Doc {
    pub layers: Vec<Layer>,
    /// Index of the current layer.
    pub cur: usize,
    /// Colour given to new entities (0 = by layer).
    pub color: u8,
    ents: BTreeMap<u32, Entity>,
    pub(crate) snap_index: std::sync::OnceLock<crate::snap::SnapIndex>,
    /// Folded name -> id, kept in step with `ents` (names are unique).
    names: HashMap<String, u32>,
    next_id: u32,
    /// Last point used by a command (for @relative input).
    pub last_pt: crate::geom::V2,
    /// Ids created by the last creating command (`#$`).
    pub last_new: Vec<u32>,
    undo: Vec<Rec>,
    redo: Vec<Rec>,
    tx: Option<Tx>,
    /// While set, the undo history is not trimmed (a batch is being collected).
    hold: bool,
    /// Bumped on every mutation; lets views cache derived data.
    pub rev: u64,
    pub saved_rev: u64,
    pub path: Option<PathBuf>,
}

impl Default for Doc {
    fn default() -> Self {
        Self::new()
    }
}

const UNDO_LIMIT: usize = 1000;

/// A name in the case-free form names are compared in.
pub fn fold_name(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Two names are the same name if they differ only in case.
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

impl Doc {
    pub fn new() -> Doc {
        Doc {
            layers: vec![Layer { name: "0".into(), color: 7, on: true }],
            cur: 0,
            color: 0,
            ents: BTreeMap::new(),
            snap_index: Default::default(),
            names: HashMap::new(),
            next_id: 1,
            last_pt: Default::default(),
            last_new: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            tx: None,
            hold: false,
            rev: 0,
            saved_rev: 0,
            path: None,
        }
    }

    pub fn ents(&self) -> impl DoubleEndedIterator<Item = &Entity> + '_ {
        self.ents.values()
    }
    pub fn ids(&self) -> Vec<u32> {
        self.ents.keys().copied().collect()
    }
    /// The ids that exist from `a` to `b` (inclusive, either order), cheaply
    /// however wide the range.
    pub fn ids_in(&self, a: u32, b: u32) -> impl Iterator<Item = u32> + '_ {
        self.ents.range(a.min(b)..=a.max(b)).map(|(k, _)| *k)
    }
    pub fn get(&self, id: u32) -> Option<&Entity> {
        self.ents.get(&id)
    }
    pub fn len(&self) -> usize {
        self.ents.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ents.is_empty()
    }
    pub fn is_dirty(&self) -> bool {
        self.rev != self.saved_rev
    }
    pub fn visible(&self, e: &Entity) -> bool {
        self.layers.get(e.layer).is_some_and(|l| l.on)
    }
    /// The colour an entity is drawn in (its own, or its layer's).
    pub fn color_of(&self, e: &Entity) -> u8 {
        if e.color != 0 {
            e.color
        } else {
            self.layers.get(e.layer).map_or(7, |l| l.color)
        }
    }
    pub fn layer_idx(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|l| l.name.eq_ignore_ascii_case(name))
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Get or create a layer; updates its colour if given.
    pub fn ensure_layer(&mut self, name: &str, color: Option<u8>) -> usize {
        self.rev += 1;
        match self.layer_idx(name) {
            Some(i) => {
                if let Some(c) = color {
                    self.layers[i].color = c;
                }
                i
            }
            None => {
                self.layers.push(Layer { name: name.to_string(), color: color.unwrap_or(7), on: true });
                self.layers.len() - 1
            }
        }
    }

    fn touch(&mut self, id: u32) {
        if let Some(tx) = self.tx.as_mut() {
            if let std::collections::btree_map::Entry::Vacant(e) = tx.touched.entry(id) {
                e.insert(self.ents.get(&id).cloned());
            }
        }
        self.rev += 1;
    }

    pub fn add(&mut self, shape: Shape) -> u32 {
        self.add_on(self.cur, shape)
    }

    pub fn add_on(&mut self, layer: usize, shape: Shape) -> u32 {
        self.add_full(layer, self.color, shape)
    }

    /// Add with an explicit layer and colour (copies keep the source's look).
    pub fn add_full(&mut self, layer: usize, color: u8, shape: Shape) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.touch(id);
        self.put(id, Some(Entity { id, layer, color, shape, name: None }));
        id
    }

    /// Set (or, with `None`, take out) the entity stored under `id`,
    /// keeping the name index in step. Every change to `ents` goes here.
    fn put(&mut self, id: u32, e: Option<Entity>) -> Option<Entity> {
        self.snap_index.take();
        let old = self.ents.remove(&id);
        self.unindex(id, old.as_ref().and_then(|o| o.name.as_deref()));
        if let Some(e) = e {
            if let Some(n) = e.name.as_deref() {
                self.names.insert(fold_name(n), id);
            }
            self.ents.insert(id, e);
        }
        old
    }

    fn unindex(&mut self, id: u32, name: Option<&str>) {
        if let Some(n) = name {
            let k = fold_name(n);
            if self.names.get(&k) == Some(&id) {
                self.names.remove(&k);
            }
        }
    }

    /// Callers keep names unique: check [`Doc::id_by_name`] first.
    pub fn set_name_of(&mut self, id: u32, name: Option<String>) {
        if !self.ents.contains_key(&id) {
            return;
        }
        self.touch(id);
        let key = name.as_deref().map(fold_name);
        let old = std::mem::replace(&mut self.ents.get_mut(&id).unwrap().name, name);
        self.unindex(id, old.as_deref());
        if let Some(k) = key {
            self.names.insert(k, id);
        }
    }

    /// The object called `name` (names ignore case, accented letters too).
    pub fn id_by_name(&self, name: &str) -> Option<u32> {
        self.names.get(&fold_name(name)).copied()
    }

    pub fn set_color_of(&mut self, id: u32, color: u8) {
        if self.ents.contains_key(&id) {
            self.touch(id);
            self.ents.get_mut(&id).unwrap().color = color;
        }
    }

    pub fn set_shape(&mut self, id: u32, shape: Shape) {
        if self.ents.contains_key(&id) {
            self.snap_index.take();
            self.touch(id);
            self.ents.get_mut(&id).unwrap().shape = shape;
        }
    }

    pub fn set_layer_of(&mut self, id: u32, layer: usize) {
        if self.ents.contains_key(&id) {
            self.touch(id);
            self.ents.get_mut(&id).unwrap().layer = layer;
        }
    }

    pub fn remove(&mut self, id: u32) -> Option<Entity> {
        if self.ents.contains_key(&id) {
            self.touch(id);
        }
        self.put(id, None)
    }

    pub fn bbox(&self, only_visible: bool) -> BBox {
        let mut bb = BBox::empty();
        for e in self.ents.values() {
            if !only_visible || self.visible(e) {
                bb.union(&e.shape.bbox());
            }
        }
        bb
    }

    // ---------------------------------------------------- transactions

    /// First entity created or changed in the open transaction whose shape is invalid.
    pub fn first_invalid_touched(&self) -> Option<u32> {
        let tx = self.tx.as_ref()?;
        tx.touched.keys().copied().find(|id| self.ents.get(id).is_some_and(|e| !e.shape.is_valid()))
    }

    pub fn begin(&mut self) {
        let clean = !self.is_dirty();
        self.tx = Some(Tx { touched: BTreeMap::new(), layers: self.layers.clone(), cur: self.cur, color: self.color, next_id: self.next_id, last_new: self.last_new.clone(), clean });
    }

    /// Close the transaction; returns true if anything changed.
    pub fn commit(&mut self) -> bool {
        let Some(tx) = self.tx.take() else { return false };
        let mut changes = Vec::new();
        for (id, before) in tx.touched {
            let after = self.ents.get(&id).cloned();
            if before != after {
                changes.push((id, before, after));
            }
        }
        let lchanged = tx.layers != self.layers || tx.cur != self.cur || tx.color != self.color;
        if changes.is_empty() && !lchanged {
            // nothing to undo, and a saved drawing is still saved
            self.next_id = tx.next_id;
            if tx.clean {
                self.saved_rev = self.rev;
            }
            return false;
        }
        self.undo.push(Rec {
            changes,
            lb: tx.layers,
            la: self.layers.clone(),
            cb: tx.cur,
            ca: self.cur,
            colb: tx.color,
            cola: self.color,
            nb: tx.next_id,
            na: self.next_id,
        });
        if self.undo.len() > UNDO_LIMIT && !self.hold {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.rev += 1;
        true
    }

    pub fn rollback(&mut self) {
        let Some(tx) = self.tx.take() else { return };
        for (id, before) in tx.touched {
            self.put(id, before);
        }
        self.layers = tx.layers;
        self.cur = tx.cur;
        self.color = tx.color;
        self.next_id = tx.next_id;
        self.last_new = tx.last_new;
        self.rev += 1;
        if tx.clean {
            self.saved_rev = self.rev;
        }
    }

    fn apply(&mut self, rec: &Rec, forward: bool) {
        for (id, before, after) in &rec.changes {
            let state = if forward { after } else { before };
            self.put(*id, state.clone());
        }
        if forward {
            self.layers = rec.la.clone();
            self.cur = rec.ca;
            self.color = rec.cola;
            self.next_id = rec.na;
        } else {
            self.layers = rec.lb.clone();
            self.cur = rec.cb;
            self.color = rec.colb;
            self.next_id = rec.nb;
        }
        self.rev += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(rec) = self.undo.pop() else { return false };
        self.apply(&rec, false);
        self.redo.push(rec);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(rec) = self.redo.pop() else { return false };
        self.apply(&rec, true);
        self.undo.push(rec);
        true
    }

    /// Start collecting a batch; returns the mark to pass to `squash_since`
    /// (keep it as one undo step) or `discard_since` (take it all back).
    /// The redo history is set aside meanwhile.
    pub fn mark(&mut self) -> Mark {
        self.hold = true;
        Mark { undo: self.undo.len(), redo: std::mem::take(&mut self.redo), next_id: self.next_id, clean: !self.is_dirty() }
    }

    /// Merge every step since `m` into one undo step, or into none if the
    /// batch left the drawing as it was (then redo still works). Returns
    /// true if a step was kept, i.e. the drawing changed.
    pub fn squash_since(&mut self, m: Mark) -> bool {
        self.hold = false;
        let mark = m.undo;
        if self.undo.len() > mark + 1 {
            let recs = self.undo.split_off(mark);
            let mut first: BTreeMap<u32, Option<Entity>> = BTreeMap::new();
            let mut last: BTreeMap<u32, Option<Entity>> = BTreeMap::new();
            for r in &recs {
                for (id, b, a) in &r.changes {
                    first.entry(*id).or_insert_with(|| b.clone());
                    last.insert(*id, a.clone());
                }
            }
            let changes = first.into_iter().filter_map(|(id, b)| {
                let a = last.remove(&id).flatten();
                (b != a).then_some((id, b, a))
            });
            let (f, l) = (&recs[0], &recs[recs.len() - 1]);
            let rec = Rec { changes: changes.collect(), lb: f.lb.clone(), la: l.la.clone(), cb: f.cb, ca: l.ca, colb: f.colb, cola: l.cola, nb: f.nb, na: l.na };
            self.undo.push(rec);
        }
        // e.g. "C 0,0 1; E #$": a step that undoes nothing is no step
        if self.undo.len() == mark + 1 && self.undo[mark].is_noop() {
            self.undo.pop();
        }
        let kept = self.undo.len() > mark;
        if !kept {
            self.redo = m.redo;
            self.next_id = m.next_id;
            if m.clean {
                self.saved_rev = self.rev;
            }
        }
        while self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        kept
    }

    /// Undo and forget every step since `m`; the redo history comes back.
    pub fn discard_since(&mut self, m: Mark) {
        while self.undo.len() > m.undo {
            let rec = self.undo.pop().unwrap();
            self.apply(&rec, false);
        }
        self.redo = m.redo;
        self.next_id = m.next_id;
        self.hold = false;
        self.rev += 1;
        if m.clean {
            self.saved_rev = self.rev;
        }
    }

    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name index says exactly what a scan of the objects says.
    fn index_matches(d: &Doc) {
        let named: Vec<(String, u32)> = d.ents().filter_map(|e| e.name.as_deref().map(|n| (fold_name(n), e.id))).collect();
        assert_eq!(d.names.len(), named.len(), "{:?}", d.names);
        for (k, id) in named {
            assert_eq!(d.names.get(&k), Some(&id));
        }
    }

    #[test]
    fn name_index_follows_every_change() {
        let mut d = Doc::new();
        let run = |d: &mut Doc, s: &str| assert!(crate::cmd::run(d, s).ok, "{s}");
        run(&mut d, "C 0,0 1 =Écrou; C 5,0 1 =b; L 0,0 1,1 =l");
        index_matches(&d);
        assert_eq!(d.id_by_name("écrou"), Some(1));
        run(&mut d, "N #b x; N #1 -; E #l; N #2 écrou");
        index_matches(&d);
        assert_eq!((d.id_by_name("ÉCROU"), d.id_by_name("b"), d.id_by_name("l")), (Some(2), None, None));
        while d.undo() {
            index_matches(&d);
        }
        while d.redo() {
            index_matches(&d);
        }
        // a statement that fails part-way, and a transaction taken back
        assert!(!crate::cmd::run(&mut d, "C 9,9 1 =écrou").ok);
        let m = d.mark();
        run(&mut d, "N #écrou -; C 1,1 1 =écrou");
        d.discard_since(m);
        index_matches(&d);
        assert_eq!(d.id_by_name("écrou"), Some(2));
    }

    #[test]
    fn rollback_restores_the_last_created() {
        let mut d = Doc::new();
        assert!(crate::cmd::run(&mut d, "C 0,0 1; C 1,1 1").ok);
        assert_eq!(d.last_new, vec![2]);
        d.begin();
        d.last_new = vec![3];
        d.rollback();
        assert_eq!(d.last_new, vec![2]);
    }
}
