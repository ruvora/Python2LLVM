//! Compiled schema references and per-call traversal state. Reference nodes
//! carry indices so recursive definitions do not create Rust ownership cycles.
use super::model::{FieldPlan, ModelOptions, fields, lookup, required, text};
use super::schema::{NativeLineError, NativeValidation, SerializationSession};
use super::*;
use pyrustc_web_compat_core::LineError;
use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};

pub(super) const MAX_REFERENCE_DEPTH: usize = 128;

pub(super) struct ModelGraph {
    root: FieldPlan,
    definitions: Rc<[FieldPlan]>,
    config: Value,
}

impl ModelGraph {
    pub(super) fn compile(
        heap: &Heap,
        raw: &Value,
        config: Option<&Value>,
        module: ObjectHandle,
        serialization: bool,
    ) -> RuntimeResult<Self> {
        let mut compiler = GraphCompiler {
            heap,
            module,
            serializer_module: serialization.then_some(module),
            by_name: HashMap::new(),
            definitions: Vec::new(),
        };
        let root = FieldPlan::compile(&mut compiler, raw, None, config, 0)?;
        let definitions = compiler
            .definitions
            .into_iter()
            .map(|slot| {
                slot.plan.ok_or_else(|| {
                    RuntimeError::ValueError(format!(
                        "CoreSchema definition {:?} was never filled",
                        slot.name
                    ))
                })
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        Ok(Self {
            root,
            definitions: definitions.into(),
            config: config.cloned().unwrap_or(Value::None),
        })
    }

    pub(super) fn title(&self) -> RuntimeResult<String> {
        self.root.title(&self.definitions, 0)
    }

    pub(super) fn hide_input(&self) -> bool {
        let mut node = &self.root;
        for _ in 0..=self.definitions.len() {
            while let FieldPlan::After { inner, .. } = node {
                node = inner;
            }
            match node {
                FieldPlan::Model(model) => return model.hide_input(),
                FieldPlan::Reference(index) => node = &self.definitions[*index],
                _ => break,
            }
        }
        false
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        self.root.edges(output);
        output.push(self.config.clone());
        for definition in self.definitions.iter() {
            definition.edges(output);
        }
    }

    pub(super) fn validate(
        &self,
        heap: &mut Heap,
        input: &Value,
        options: ModelOptions,
        self_instance: Option<&Value>,
        context: Value,
    ) -> NativeValidation {
        let mut state = ValidationState {
            options,
            score: Score::default(),
            references: ActiveReferences::new(&self.definitions),
            definitions: &self.definitions,
            scope: ValidationScope {
                config: self.config.clone(), context,
                data: Value::None, field_name: Value::None,
            },
        };
        self.root
            .validate_with_instance(heap, input, &mut state, self_instance)
    }

    pub(super) fn serialize(
        &self,
        heap: &mut Heap,
        value: &Value,
        session: &SerializationSession,
    ) -> RuntimeResult<Value> {
        let mut state = SerializationState {
            json: session.options.json,
            by_alias: session.options.by_alias,
            exclude_none: session.options.exclude_none,
            session,
            references: ActiveReferences::new(&self.definitions),
        };
        self.root.serialize(heap, value, &mut state)
    }

    pub(super) fn direct_json(
        &self,
        heap: &mut Heap,
        value: &Value,
        session: &SerializationSession,
    ) -> RuntimeResult<Option<Json>> {
        let FieldPlan::Model(model) = &self.root else {
            return Ok(None);
        };
        let mut state = SerializationState {
            json: true,
            by_alias: session.options.by_alias,
            exclude_none: session.options.exclude_none,
            session,
            references: ActiveReferences::new(&self.definitions),
        };
        model.direct_json(heap, value, &mut state)
    }
}

struct DefinitionSlot {
    name: String,
    source: Option<Value>,
    plan: Option<FieldPlan>,
}

pub(super) struct GraphCompiler<'a> {
    pub heap: &'a Heap,
    pub module: ObjectHandle,
    pub serializer_module: Option<ObjectHandle>,
    by_name: HashMap<String, usize>,
    definitions: Vec<DefinitionSlot>,
}

impl GraphCompiler<'_> {
    pub(super) fn reference(&mut self, name: String) -> usize {
        if let Some(index) = self.by_name.get(&name) {
            return *index;
        }
        let index = self.definitions.len();
        self.by_name.insert(name.clone(), index);
        self.definitions.push(DefinitionSlot {
            name,
            source: None,
            plan: None,
        });
        index
    }

    pub(super) fn compile_definitions(
        &mut self,
        input: &Value,
        strict: Option<bool>,
        depth: usize,
    ) -> RuntimeResult<()> {
        let heap = self.heap;
        let list = input.object().ok_or_else(|| {
            RuntimeError::TypeError("CoreSchema definitions must be a list".into())
        })?;
        let mut pending = Vec::new();
        for source in heap.list_items(list)? {
            let record = fields(heap, &source)?;
            let name = text(heap, required(&record, "ref")?, "ref")?;
            let index = self.reference(name.clone());
            let slot = &mut self.definitions[index];
            if let Some(existing) = &slot.source {
                if *existing != source {
                    return Err(RuntimeError::ValueError(format!(
                        "CoreSchema definition {name:?} was provided twice"
                    )));
                }
                continue;
            }
            slot.source = Some(source.clone());
            pending.push((index, source));
        }
        for (index, source) in pending {
            let definition = FieldPlan::compile(self, &source, strict, None, depth + 1)?;
            self.definitions[index].plan = Some(definition);
        }
        Ok(())
    }
}

struct ActiveReferences<'graph> {
    definitions: &'graph [FieldPlan],
    active: HashSet<(usize, Option<ObjectHandle>)>,
    depth: usize,
}

impl<'graph> ActiveReferences<'graph> {
    fn new(definitions: &'graph [FieldPlan]) -> Self {
        Self {
            definitions,
            active: HashSet::new(),
            depth: 0,
        }
    }

    fn enter(&mut self, id: usize, input: &Value) -> Option<(usize, Option<ObjectHandle>)> {
        let tag = (id, input.object());
        if self.depth >= MAX_REFERENCE_DEPTH || !self.active.insert(tag) {
            return None;
        }
        self.depth += 1;
        Some(tag)
    }

    fn leave(&mut self, tag: (usize, Option<ObjectHandle>)) {
        self.depth -= 1;
        self.active.remove(&tag);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Exactness {
    Lax,
    Strict,
    Exact,
}

#[derive(Clone, Copy)]
pub(super) struct Score {
    pub exactness: Exactness,
    pub fields: Option<usize>,
}

impl Default for Score {
    fn default() -> Self {
        Self {
            exactness: Exactness::Exact,
            fields: None,
        }
    }
}

impl Score {
    pub(super) fn merge(&mut self, candidate: Self) {
        self.exactness = self.exactness.min(candidate.exactness);
        if let Some(count) = candidate.fields {
            self.fields = Some(self.fields.unwrap_or(0).saturating_add(count));
        }
    }

    pub(super) fn better_than(self, other: Self) -> bool {
        match (self.fields, other.fields) {
            (Some(new), Some(old)) if new != old => new > old,
            _ => self.exactness > other.exactness,
        }
    }
}

pub(super) struct ValidationState<'graph> {
    pub options: ModelOptions,
    pub score: Score,
    references: ActiveReferences<'graph>,
    definitions: &'graph Rc<[FieldPlan]>,
    pub scope: ValidationScope,
}

#[derive(Clone, Debug)]
pub(super) struct ValidationScope {
    pub config: Value,
    pub context: Value,
    pub data: Value,
    pub field_name: Value,
}

impl ValidationScope {
    pub(super) fn edges(&self) -> [Value; 4] {
        [self.config.clone(), self.context.clone(), self.data.clone(), self.field_name.clone()]
    }
}

#[derive(Clone)]
pub(super) struct ValidationSnapshot {
    definitions: Rc<[FieldPlan]>,
    options: ModelOptions,
    scope: ValidationScope,
    active: HashSet<(usize, Option<ObjectHandle>)>,
    depth: usize,
}

impl ValidationSnapshot {
    pub(super) fn resume(&self) -> ValidationState<'_> {
        ValidationState {
            options: self.options,
            scope: self.scope.clone(),
            score: Score::default(),
            definitions: &self.definitions,
            references: ActiveReferences {
                definitions: &self.definitions,
                active: self.active.clone(),
                depth: self.depth,
            },
        }
    }

    pub(super) fn detach(&mut self) {
        self.active.clear();
        self.depth = 0;
    }

    pub(super) fn edges(&self, output: &mut Vec<Value>) {
        output.extend(self.scope.edges());
        output.extend(self.active.iter().filter_map(|(_, handle)| handle.map(Value::Object)));
        for definition in self.definitions.iter() {
            definition.edges(output);
        }
    }
}

impl<'graph> ValidationState<'graph> {
    pub(super) fn snapshot(&self) -> ValidationSnapshot {
        ValidationSnapshot {
            definitions: self.definitions.clone(),
            options: self.options,
            scope: self.scope.clone(),
            active: self.references.active.clone(),
            depth: self.references.depth,
        }
    }

    pub(super) fn title(&self, node: &FieldPlan) -> RuntimeResult<String> {
        node.title(self.references.definitions, 0)
    }

    pub(super) fn validate_reference(
        &mut self,
        heap: &mut Heap,
        id: usize,
        input: &Value,
        self_instance: Option<&Value>,
    ) -> NativeValidation {
        let Some(tag) = self.references.enter(id, input) else {
            let line = NativeLineError::from(LineError {
                kind: "recursion_loop".into(),
                msg: "Recursion error - cyclic reference detected".into(),
                loc: Vec::new(),
                input: Json::Null,
                ctx: None,
            })
            .with_original(heap, input.clone(), Value::None)?;
            return Ok(Err(vec![line]));
        };
        let definitions = self.references.definitions;
        let result = definitions[id].validate_with_instance(heap, input, self, self_instance);
        self.references.leave(tag);
        result
    }
}

pub(super) struct SerializationState<'graph> {
    pub json: bool,
    pub by_alias: Option<bool>,
    pub exclude_none: bool,
    pub session: &'graph SerializationSession,
    references: ActiveReferences<'graph>,
}

impl SerializationState<'_> {
    pub(super) fn definitions(&self) -> &[FieldPlan] {
        self.references.definitions
    }

    pub(super) fn serialize_reference(
        &mut self,
        heap: &mut Heap,
        id: usize,
        value: &Value,
    ) -> RuntimeResult<Value> {
        let Some(tag) = self.references.enter(id, value) else {
            return Err(RuntimeError::ValueError(
                "Circular reference detected (id repeated)".into(),
            ));
        };
        let definitions = self.references.definitions;
        let result = definitions[id].serialize(heap, value, self);
        self.references.leave(tag);
        result
    }
}

pub(super) fn outer_title(heap: &Heap, config: Option<&Value>) -> RuntimeResult<Option<String>> {
    let Some(config) = config.filter(|value| **value != Value::None) else {
        return Ok(None);
    };
    let config = fields(heap, config)?;
    lookup(&config, "title")
        .map(|value| text(heap, value, "title"))
        .transpose()
}
