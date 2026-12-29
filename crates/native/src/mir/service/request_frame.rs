//! Verified storage for request resources that outlive the endpoint call.

use super::{handoff, state};
use crate::{SemanticType as Ty, Span, hir};
use std::collections::BTreeMap;

fn expression(ty: Ty, kind: hir::Expr) -> hir::Expression {
    hir::Expression { ty, kind, span: Span(0) }
}

fn constant(value: hir::Constant) -> hir::Expression {
    expression(value.ty(), hir::Expr::Constant(value))
}

fn read(index: usize, ty: Ty) -> hir::Expression {
    expression(ty, hir::Expr::Read(hir::LocalId(index)))
}

enum Capture {
    Slot(usize),
    Context,
    None,
}

struct Acquisition {
    active: usize,
    arguments: Vec<Capture>,
    cleanup: usize,
}

pub(super) struct Frame {
    pub class: usize,
    context: Option<Ty>,
    slots: Vec<hir::Expression>,
    positions: BTreeMap<Vec<usize>, usize>,
    acquisitions: Vec<Acquisition>,
}

impl Frame {
    pub fn new(class: usize, context: Option<Ty>) -> Self {
        let slots = context.iter().map(|ty| expression(ty.clone(), hir::Expr::Dict(Vec::new()))).collect();
        Self { class, context, slots, positions: BTreeMap::new(), acquisitions: Vec::new() }
    }

    fn slot(&mut self, initial: hir::Expression) -> usize {
        let index = self.slots.len();
        self.slots.push(initial);
        index
    }

    pub fn add(&mut self, path: &[usize], arguments: impl Iterator<Item = (bool, Ty)>, cleanup: usize)
        -> Result<(), &'static str>
    {
        let active = self.slot(constant(hir::Constant::Bool(false)));
        let arguments = arguments.map(|(context, ty)| {
            if context {
                return Ok(Capture::Context);
            }
            let initial = match ty {
                Ty::None => return Ok(Capture::None),
                Ty::Int => constant(hir::Constant::Int(0)),
                Ty::Bool => constant(hir::Constant::Bool(false)),
                Ty::Float => constant(hir::Constant::Float(0.0)),
                _ => return Err("Native request cleanup requires scalar arguments or Request context"),
            };
            Ok(Capture::Slot(self.slot(initial)))
        }).collect::<Result<_, _>>()?;
        if self.positions.insert(path.to_vec(), self.acquisitions.len()).is_some() {
            return Err("duplicate Native request resource occurrence");
        }
        self.acquisitions.push(Acquisition { active, arguments, cleanup });
        Ok(())
    }

    fn field(&self, frame: hir::LocalId, field: usize) -> hir::Expression {
        expression(self.slots[field].ty.clone(), hir::Expr::Field(
            Box::new(read(frame.0, Ty::Record(self.class))), field,
        ))
    }

    pub fn context(&self, frame: hir::LocalId) -> Option<hir::Expression> {
        self.context.as_ref().map(|_| self.field(frame, 0))
    }

    fn store(&self, frame: hir::LocalId, field: usize, value: hir::Expression) -> hir::Statement {
        hir::Statement::StoreField {
            record: read(frame.0, Ty::Record(self.class)), field, value, update: None,
        }
    }

    pub fn acquire(&self, frame: hir::LocalId, path: &[usize], arguments: impl Iterator<Item = hir::Expression>)
        -> Result<Vec<hir::Statement>, &'static str>
    {
        let index = *self.positions.get(path).ok_or("missing Native request resource slot")?;
        let acquisition = &self.acquisitions[index];
        let mut body = acquisition.arguments.iter().zip(arguments).filter_map(|(capture, value)| {
            match capture {
                Capture::Slot(field) => Some(self.store(frame, *field, value)),
                Capture::Context | Capture::None => None,
            }
        }).collect::<Vec<_>>();
        body.push(self.store(frame, acquisition.active, constant(hir::Constant::Bool(true))));
        Ok(body)
    }

    pub fn record(&self) -> hir::Record {
        let fields = self.slots.iter().enumerate().map(|(index, value)| (format!("slot{index}"), value.ty.clone())).collect::<Vec<_>>();
        hir::Record {
            name: "_SvcRequestFrame".into(), params: fields.iter().map(|(_, ty)| ty.clone()).collect(),
            initializers: (0..fields.len()).map(|index| (index, hir::FieldInit::Param(index))).collect(), fields,
        }
    }

    pub fn lower(self, classes: state::Classes, first_helper: usize) -> Vec<hir::Function> {
        let mut params = [classes.module, classes.application].into_iter().flatten().map(Ty::Record).collect::<Vec<_>>();
        let frame = hir::LocalId(params.len());
        params.push(Ty::Record(self.class));
        let mut functions = Vec::new();
        for acquisition in &self.acquisitions {
            let mut args = acquisition.arguments.iter().map(|capture| match capture {
                Capture::Slot(field) => self.field(frame, *field),
                Capture::Context => self.field(frame, 0),
                Capture::None => constant(hir::Constant::None),
            }).collect::<Vec<_>>();
            args.extend(params[..frame.0].iter().cloned().enumerate().map(|(index, ty)| read(index, ty)));
            let cleanup = hir::Statement::Evaluate(expression(Ty::None, hir::Expr::Call {
                function: acquisition.cleanup,
                args: hir::CallArguments { parameter_order: Some((0..args.len()).collect()), source_order: args },
            }));
            let finalize = hir::Statement::If {
                condition: self.field(frame, acquisition.active),
                yes: vec![self.store(frame, acquisition.active, constant(hir::Constant::Bool(false))), cleanup],
                no: Vec::new(),
            };
            // Read the borrowed Request context inside the helper. Only the
            // stable frame and shared state handles cross unwind edges.
            functions.push(hir::Function {
                name: format!("<service-request-release-{}>", functions.len()),
                params: params.clone(),
                locals: params.clone(),
                body: vec![finalize, hir::Statement::Return(constant(hir::Constant::None))],
                result: Ty::None,
                recurrent_records: Vec::new(),
            });
        }
        let mut body = vec![hir::Statement::Return(constant(hir::Constant::None))];
        // Wrap from newest to oldest, so an exception still unwinds older owners.
        for function in (first_helper..first_helper + functions.len()).rev() {
            let args = params.iter().cloned().enumerate().map(|(index, ty)| read(index, ty)).collect::<Vec<_>>();
            let finalize = hir::Statement::Evaluate(expression(Ty::None, hir::Expr::Call {
                function,
                args: hir::CallArguments { parameter_order: Some((0..args.len()).collect()), source_order: args },
            }));
            body = vec![hir::Statement::Try {
                body, handlers: Vec::new(), otherwise: Vec::new(), finally: vec![finalize], span: Span(0),
            }];
        }
        let cleanup = hir::Function {
            name: handoff::REQUEST_CLEANUP.into(), params: params.clone(), locals: params,
            body, result: Ty::None, recurrent_records: Vec::new(),
        };
        let factory = hir::Function {
            name: handoff::REQUEST_FACTORY.into(), params: Vec::new(), locals: Vec::new(),
            body: vec![hir::Statement::Return(expression(Ty::Record(self.class), hir::Expr::Record {
                class: self.class,
                args: hir::CallArguments {
                    parameter_order: Some((0..self.slots.len()).collect()), source_order: self.slots,
                },
            }))],
            result: Ty::Record(self.class), recurrent_records: Vec::new(),
        };
        functions.extend([factory, cleanup]);
        functions
    }
}
