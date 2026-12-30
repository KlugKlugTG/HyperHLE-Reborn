/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSPredicate`, `NSComparisonPredicate`, `NSCompoundPredicate` and
//! `NSExpression`.
//!
//! References:
//! - Apple's [Predicate Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/Predicates/AdditionalChapters/Introduction.html)
//! - GNUstep's and mySTEP's `NSPredicate.m`, which also scan the format
//!   string by recursive descent and then evaluate a tree.

mod format;

use std::rc::Rc;

use super::{ns_array, ns_string, NSComparisonResult, NSInteger, NSUInteger};
use crate::abi::{CallFromHost, DotDotDot, GuestFunction, VaList};
use crate::frameworks::core_foundation::cf_string::strip_diacritics;
use crate::frameworks::icu_regex::{captures_from, compile, IcuRegexFlags};
use crate::mem::ConstPtr;
use crate::objc::{
    autorelease, id, msg, msg_class, msg_send, msg_super, nil, objc_classes, release, retain,
    Class, ClassExports, HostObject, NSZonePtr, SEL,
};
use crate::Environment;

/// A part of a predicate that has a value.
enum Expr {
    Evaluated,
    /// A strong reference, or nil.
    Constant(id),
    KeyPath(String),
    Variable(String),
    Aggregate(Vec<Rc<Expr>>),
    Function(String, Vec<Rc<Expr>>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Operator {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
    NotEqual,
    Matches,
    Like,
    BeginsWith,
    EndsWith,
    In,
    Selector(SEL),
    Contains,
    Between,
}

/// `NSPredicateOperatorType` and the spelling in a format string.
const OPERATORS: &[(Operator, NSUInteger, &str)] = &[
    (Operator::Less, 0, "<"),
    (Operator::LessOrEqual, 1, "<="),
    (Operator::Greater, 2, ">"),
    (Operator::GreaterOrEqual, 3, ">="),
    (Operator::Equal, 4, "=="),
    (Operator::NotEqual, 5, "!="),
    (Operator::Matches, 6, "MATCHES"),
    (Operator::Like, 7, "LIKE"),
    (Operator::BeginsWith, 8, "BEGINSWITH"),
    (Operator::EndsWith, 9, "ENDSWITH"),
    (Operator::In, 10, "IN"),
    (Operator::Contains, 99, "CONTAINS"),
    (Operator::Between, 100, "BETWEEN"),
];
const NSCustomSelectorPredicateOperatorType: NSUInteger = 11;

type NSComparisonPredicateModifier = NSUInteger;
const NSDirectPredicateModifier: NSComparisonPredicateModifier = 0;
const NSAllPredicateModifier: NSComparisonPredicateModifier = 1;
const NSAnyPredicateModifier: NSComparisonPredicateModifier = 2;

type NSComparisonPredicateOptions = NSUInteger;
const NSCaseInsensitivePredicateOption: NSComparisonPredicateOptions = 1;
const NSDiacriticInsensitivePredicateOption: NSComparisonPredicateOptions = 2;
const NSNormalizedPredicateOption: NSComparisonPredicateOptions = 4;

type NSCompoundPredicateType = NSUInteger;
const NSNotPredicateType: NSCompoundPredicateType = 0;
const NSAndPredicateType: NSCompoundPredicateType = 1;
const NSOrPredicateType: NSCompoundPredicateType = 2;

struct Comparison {
    left: Rc<Expr>,
    right: Rc<Expr>,
    operator: Operator,
    modifier: NSComparisonPredicateModifier,
    options: NSComparisonPredicateOptions,
}

enum Node {
    Constant(bool),
    Comparison(Comparison),
    Compound(NSCompoundPredicateType, Vec<Rc<Node>>),
    /// A strong reference to another predicate, which can have a class of the
    /// app.
    Predicate(id),
    /// `BOOL (^)(id evaluatedObject, NSDictionary *bindings)`, copied.
    Block(id),
}

struct NSPredicateHostObject {
    node: Rc<Node>,
}
impl HostObject for NSPredicateHostObject {}
impl Default for NSPredicateHostObject {
    fn default() -> Self {
        NSPredicateHostObject {
            node: Rc::new(Node::Constant(false)),
        }
    }
}

struct NSExpressionHostObject {
    expr: Rc<Expr>,
}
impl HostObject for NSExpressionHostObject {}
impl Default for NSExpressionHostObject {
    fn default() -> Self {
        NSExpressionHostObject {
            expr: Rc::new(Expr::Evaluated),
        }
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSPredicate: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<NSPredicateHostObject>::default(), &mut env.mem)
}

+ (id)predicateWithValue:(bool)value {
    new_predicate(env, this, Rc::new(Node::Constant(value)))
}

+ (id)predicateWithFormat:(id)format, ...args { // NSString*
    predicate_with_format(env, this, format, Arguments::List(args.start()))
}
+ (id)predicateWithFormat:(id)format // NSString*
                arguments:(VaList)arguments {
    predicate_with_format(env, this, format, Arguments::List(arguments))
}
+ (id)predicateWithFormat:(id)format // NSString*
            argumentArray:(id)arguments { // NSArray*
    predicate_with_format(env, this, format, Arguments::Array(arguments, 0))
}

+ (id)predicateWithBlock:(id)block {
    let copy = crate::libc::blocks::_Block_copy(env, block.cast().cast_const());
    new_predicate(env, this, Rc::new(Node::Block(copy.cast_mut().cast())))
}

- (id)copyWithZone:(NSZonePtr)_zone {
    retain(env, this)
}

- (())dealloc {
    let host = std::mem::take(env.objc.borrow_mut::<NSPredicateHostObject>(this));
    release_node(env, host.node);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (bool)evaluateWithObject:(id)object {
    msg![env; this evaluateWithObject:object substitutionVariables:nil]
}

- (bool)evaluateWithObject:(id)object
     substitutionVariables:(id)variables { // NSDictionary*
    let node = node_of(env, this);
    // The app's code can release the predicate.
    retain(env, this);
    let result = evaluate(env, &node, object, variables);
    drop(node);
    release(env, this);
    result
}

- (id)predicateWithSubstitutionVariables:(id)variables { // NSDictionary*
    let node = node_of(env, this);
    let node = substitute(env, &node, variables);
    let class: Class = msg_class![env; NSPredicate class];
    new_predicate(env, class, node)
}

- (id)predicateFormat {
    let node = node_of(env, this);
    let format = describe_node(env, &node);
    let format = ns_string::from_rust_string(env, format);
    autorelease(env, format)
}
- (id)description {
    msg![env; this predicateFormat]
}

- (bool)isEqual:(id)other {
    if this == other {
        return true;
    }
    let class: Class = msg_class![env; NSPredicate class];
    if other == nil || !msg![env; other isKindOfClass:class] {
        return false;
    }
    let ours: id = msg![env; this predicateFormat];
    let theirs: id = msg![env; other predicateFormat];
    msg![env; ours isEqualToString:theirs]
}
- (NSUInteger)hash {
    let format: id = msg![env; this predicateFormat];
    msg![env; format hash]
}

@end

@implementation NSCompoundPredicate: NSPredicate

+ (id)notPredicateWithSubpredicate:(id)predicate {
    let predicates: id = msg_class![env; NSArray arrayWithObject:predicate];
    compound(env, this, NSNotPredicateType, predicates)
}
+ (id)andPredicateWithSubpredicates:(id)predicates { // NSArray*
    compound(env, this, NSAndPredicateType, predicates)
}
+ (id)orPredicateWithSubpredicates:(id)predicates { // NSArray*
    compound(env, this, NSOrPredicateType, predicates)
}

- (id)initWithType:(NSCompoundPredicateType)type_
     subpredicates:(id)predicates { // NSArray*
    let node = compound_node(env, type_, predicates);
    env.objc.borrow_mut::<NSPredicateHostObject>(this).node = node;
    this
}

- (NSCompoundPredicateType)compoundPredicateType {
    match &*node_of(env, this) {
        Node::Compound(type_, _) => *type_,
        _ => NSAndPredicateType,
    }
}

- (id)subpredicates { // NSArray*
    let node = node_of(env, this);
    let Node::Compound(_, parts) = &*node else {
        return msg_class![env; NSArray array];
    };
    let class: Class = msg_class![env; NSPredicate class];
    let mut predicates = Vec::new();
    for part in parts {
        let predicate = if let Node::Predicate(predicate) = **part {
            predicate
        } else {
            new_predicate(env, class, part.clone())
        };
        predicates.push(retain(env, predicate));
    }
    let array = ns_array::from_vec(env, predicates);
    autorelease(env, array)
}

@end

@implementation NSComparisonPredicate: NSPredicate

+ (id)predicateWithLeftExpression:(id)left // NSExpression*
                  rightExpression:(id)right // NSExpression*
                         modifier:(NSComparisonPredicateModifier)modifier
                             type:(NSUInteger)type_
                          options:(NSComparisonPredicateOptions)options {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithLeftExpression:left
                                       rightExpression:right
                                              modifier:modifier
                                                  type:type_
                                               options:options];
    autorelease(env, new)
}
+ (id)predicateWithLeftExpression:(id)left // NSExpression*
                  rightExpression:(id)right // NSExpression*
                   customSelector:(SEL)selector {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithLeftExpression:left
                                       rightExpression:right
                                        customSelector:selector];
    autorelease(env, new)
}

- (id)initWithLeftExpression:(id)left // NSExpression*
             rightExpression:(id)right // NSExpression*
                    modifier:(NSComparisonPredicateModifier)modifier
                        type:(NSUInteger)type_
                     options:(NSComparisonPredicateOptions)options {
    let operator = OPERATORS.iter().find(|&&(_, number, _)| number == type_);
    let node = Node::Comparison(Comparison {
        left: expr_of(env, left),
        right: expr_of(env, right),
        operator: operator.map_or(Operator::Equal, |&(operator, _, _)| operator),
        modifier,
        options,
    });
    env.objc.borrow_mut::<NSPredicateHostObject>(this).node = Rc::new(node);
    this
}
- (id)initWithLeftExpression:(id)left // NSExpression*
             rightExpression:(id)right // NSExpression*
              customSelector:(SEL)selector {
    let node = Node::Comparison(Comparison {
        left: expr_of(env, left),
        right: expr_of(env, right),
        operator: Operator::Selector(selector),
        modifier: NSDirectPredicateModifier,
        options: 0,
    });
    env.objc.borrow_mut::<NSPredicateHostObject>(this).node = Rc::new(node);
    this
}

- (id)leftExpression {
    let Node::Comparison(comparison) = &*node_of(env, this) else { return nil; };
    new_expression(env, comparison.left.clone())
}
- (id)rightExpression {
    let Node::Comparison(comparison) = &*node_of(env, this) else { return nil; };
    new_expression(env, comparison.right.clone())
}
- (NSComparisonPredicateModifier)comparisonPredicateModifier {
    let Node::Comparison(comparison) = &*node_of(env, this) else { return 0; };
    comparison.modifier
}
- (NSUInteger)predicateOperatorType {
    let Node::Comparison(comparison) = &*node_of(env, this) else { return 0; };
    OPERATORS
        .iter()
        .find(|&&(operator, _, _)| operator == comparison.operator)
        .map_or(NSCustomSelectorPredicateOperatorType, |&(_, number, _)| number)
}
- (NSComparisonPredicateOptions)options {
    let Node::Comparison(comparison) = &*node_of(env, this) else { return 0; };
    comparison.options
}
- (SEL)customSelector {
    match &*node_of(env, this) {
        Node::Comparison(Comparison { operator: Operator::Selector(selector), .. }) => *selector,
        _ => SEL::null(),
    }
}

@end

@implementation NSExpression: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<NSExpressionHostObject>::default(), &mut env.mem)
}

+ (id)expressionForConstantValue:(id)value {
    retain(env, value);
    new_expression(env, Rc::new(Expr::Constant(value)))
}
+ (id)expressionForEvaluatedObject {
    new_expression(env, Rc::new(Expr::Evaluated))
}
+ (id)expressionForVariable:(id)name { // NSString*
    let name = ns_string::to_rust_string(env, name).into_owned();
    new_expression(env, Rc::new(Expr::Variable(name)))
}
+ (id)expressionForKeyPath:(id)path { // NSString*
    let path = ns_string::to_rust_string(env, path).into_owned();
    new_expression(env, Rc::new(Expr::KeyPath(path)))
}
+ (id)expressionForAggregate:(id)expressions { // NSArray*
    let parts = exprs_of(env, expressions);
    new_expression(env, Rc::new(Expr::Aggregate(parts)))
}
+ (id)expressionForFunction:(id)name // NSString*
                  arguments:(id)arguments { // NSArray*
    let name = ns_string::to_rust_string(env, name).into_owned();
    let arguments = exprs_of(env, arguments);
    new_expression(env, Rc::new(Expr::Function(name, arguments)))
}
+ (id)expressionWithFormat:(id)format, ...args { // NSString*
    expression_with_format(env, format, Arguments::List(args.start()))
}
+ (id)expressionWithFormat:(id)format // NSString*
             argumentArray:(id)arguments { // NSArray*
    expression_with_format(env, format, Arguments::Array(arguments, 0))
}

- (id)initWithExpressionType:(NSUInteger)_type {
    this
}

- (id)copyWithZone:(NSZonePtr)_zone {
    retain(env, this)
}

- (())dealloc {
    let host = std::mem::take(env.objc.borrow_mut::<NSExpressionHostObject>(this));
    release_expr(env, host.expr);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)expressionValueWithObject:(id)object
                        context:(id)context { // NSMutableDictionary*
    let expr = expr_of(env, this);
    value_of(env, &expr, object, context)
}

// NSExpressionType
- (NSUInteger)expressionType {
    match &*expr_of(env, this) {
        Expr::Constant(_) => 0,
        Expr::Evaluated => 1,
        Expr::Variable(_) => 2,
        Expr::KeyPath(_) => 3,
        Expr::Function(..) => 4,
        Expr::Aggregate(_) => 14,
    }
}
- (id)constantValue {
    match *expr_of(env, this) {
        Expr::Constant(value) => value,
        _ => nil,
    }
}
- (id)keyPath {
    let Expr::KeyPath(path) = &*expr_of(env, this) else { return nil; };
    let path = ns_string::from_rust_string(env, path.clone());
    autorelease(env, path)
}
- (id)variable {
    let Expr::Variable(name) = &*expr_of(env, this) else { return nil; };
    let name = ns_string::from_rust_string(env, name.clone());
    autorelease(env, name)
}
- (id)function {
    let Expr::Function(name, _) = &*expr_of(env, this) else { return nil; };
    let name = ns_string::from_rust_string(env, name.clone());
    autorelease(env, name)
}
- (id)arguments {
    let Expr::Function(_, parts) = &*expr_of(env, this) else { return nil; };
    expression_array(env, parts)
}
- (id)collection {
    let Expr::Aggregate(parts) = &*expr_of(env, this) else { return nil; };
    expression_array(env, parts)
}

- (id)description {
    let expr = expr_of(env, this);
    let description = describe_expr(env, &expr);
    let description = ns_string::from_rust_string(env, description);
    autorelease(env, description)
}

@end

};

// MARK: - Objects

fn node_of(env: &mut Environment, predicate: id) -> Rc<Node> {
    env.objc
        .borrow::<NSPredicateHostObject>(predicate)
        .node
        .clone()
}

/// Takes over the node and returns an autoreleased predicate.
fn new_predicate(env: &mut Environment, class: Class, node: Rc<Node>) -> id {
    let base: Class = msg_class![env; NSPredicate class];
    let class = match *node {
        _ if class != base => class,
        Node::Comparison(_) => msg_class![env; NSComparisonPredicate class],
        Node::Compound(..) => msg_class![env; NSCompoundPredicate class],
        _ => class,
    };
    let new: id = msg![env; class alloc];
    env.objc.borrow_mut::<NSPredicateHostObject>(new).node = node;
    autorelease(env, new)
}

fn compound_node(env: &mut Environment, type_: NSCompoundPredicateType, array: id) -> Rc<Node> {
    let mut parts = Vec::new();
    for predicate in elements(env, array) {
        retain(env, predicate);
        parts.push(Rc::new(Node::Predicate(predicate)));
    }
    Rc::new(Node::Compound(type_, parts))
}

fn compound(
    env: &mut Environment,
    class: Class,
    type_: NSCompoundPredicateType,
    predicates: id,
) -> id {
    let node = compound_node(env, type_, predicates);
    new_predicate(env, class, node)
}

fn expr_of(env: &mut Environment, expression: id) -> Rc<Expr> {
    if expression == nil {
        return Rc::new(Expr::Constant(nil));
    }
    env.objc
        .borrow::<NSExpressionHostObject>(expression)
        .expr
        .clone()
}

/// An aggregate can also contain the constants themselves.
fn exprs_of(env: &mut Environment, array: id) -> Vec<Rc<Expr>> {
    let class: Class = msg_class![env; NSExpression class];
    let mut exprs = Vec::new();
    for object in elements(env, array) {
        exprs.push(if msg![env; object isKindOfClass:class] {
            expr_of(env, object)
        } else {
            retain(env, object);
            Rc::new(Expr::Constant(object))
        });
    }
    exprs
}

/// Takes over the expression and returns an autoreleased `NSExpression`.
fn new_expression(env: &mut Environment, expr: Rc<Expr>) -> id {
    let new: id = msg_class![env; NSExpression alloc];
    env.objc.borrow_mut::<NSExpressionHostObject>(new).expr = expr;
    autorelease(env, new)
}

fn expression_array(env: &mut Environment, parts: &[Rc<Expr>]) -> id {
    let mut expressions = Vec::new();
    for part in parts {
        let expression = new_expression(env, part.clone());
        expressions.push(retain(env, expression));
    }
    let array = ns_array::from_vec(env, expressions);
    autorelease(env, array)
}

/// The last owner of a part releases the objects in it.
fn release_expr(env: &mut Environment, expr: Rc<Expr>) {
    match Rc::try_unwrap(expr) {
        Ok(Expr::Constant(value)) => release(env, value),
        Ok(Expr::Aggregate(parts) | Expr::Function(_, parts)) => {
            for part in parts {
                release_expr(env, part);
            }
        }
        _ => (),
    }
}

fn release_node(env: &mut Environment, node: Rc<Node>) {
    match Rc::try_unwrap(node) {
        Ok(Node::Comparison(comparison)) => {
            release_expr(env, comparison.left);
            release_expr(env, comparison.right);
        }
        Ok(Node::Compound(_, parts)) => {
            for part in parts {
                release_node(env, part);
            }
        }
        Ok(Node::Predicate(predicate)) => release(env, predicate),
        Ok(Node::Block(block)) => {
            crate::libc::blocks::_Block_release(env, block.cast().cast_const());
        }
        _ => (),
    }
}

// MARK: - Format strings

enum Arguments {
    List(VaList),
    /// An `NSArray*` and the index of the next argument.
    Array(id, NSUInteger),
}

impl Arguments {
    /// The object for a conversion in the format string, autoreleased.
    fn next(&mut self, env: &mut Environment, conversion: &str) -> id {
        let args = match self {
            Arguments::Array(array, index) => {
                let count: NSUInteger = msg![env; (*array) count];
                if *index >= count {
                    return nil;
                }
                *index += 1;
                return msg![env; (*array) objectAtIndex:(*index - 1)];
            }
            Arguments::List(args) => args,
        };
        let wide = conversion.starts_with("ll") || conversion.starts_with('q');
        match conversion.chars().last() {
            Some('d' | 'i') if wide => {
                let value: i64 = args.next(env);
                msg_class![env; NSNumber numberWithLongLong:value]
            }
            Some('d' | 'i' | 'c') => {
                let value: i32 = args.next(env);
                msg_class![env; NSNumber numberWithInt:value]
            }
            Some('u' | 'x' | 'X' | 'o') if wide => {
                let value: u64 = args.next(env);
                msg_class![env; NSNumber numberWithUnsignedLongLong:value]
            }
            Some('u' | 'x' | 'X' | 'o') => {
                let value: u32 = args.next(env);
                msg_class![env; NSNumber numberWithUnsignedInt:value]
            }
            Some('f' | 'g' | 'e' | 'a' | 'F' | 'G' | 'E') => {
                let value: f64 = args.next(env);
                msg_class![env; NSNumber numberWithDouble:value]
            }
            Some('s') => {
                let value: ConstPtr<u8> = args.next(env);
                msg_class![env; NSString stringWithUTF8String:value]
            }
            _ => args.next(env),
        }
    }
}

fn unparsable(env: &mut Environment, format: &str) -> id {
    let name = ns_string::get_static_str(env, "NSInvalidArgumentException");
    let reason = format!("Unable to parse the format string \"{format}\"");
    let reason = ns_string::from_rust_string(env, reason);
    autorelease(env, reason);
    let exception: id = msg_class![env; NSException exceptionWithName:name
                                                               reason:reason
                                                             userInfo:nil];
    crate::objc::objc_exception_throw(env, exception);
    nil
}

fn predicate_with_format(
    env: &mut Environment,
    class: Class,
    format: id,
    arguments: Arguments,
) -> id {
    let format = ns_string::to_rust_string(env, format).into_owned();
    match format::parse_predicate(env, &format, arguments) {
        Some(node) => new_predicate(env, class, node),
        None => unparsable(env, &format),
    }
}

fn expression_with_format(env: &mut Environment, format: id, arguments: Arguments) -> id {
    let format = ns_string::to_rust_string(env, format).into_owned();
    match format::parse_expression(env, &format, arguments) {
        Some(expr) => new_expression(env, expr),
        None => unparsable(env, &format),
    }
}

// MARK: - Substitution

fn substitute(env: &mut Environment, node: &Rc<Node>, variables: id) -> Rc<Node> {
    match &**node {
        Node::Comparison(comparison) => Rc::new(Node::Comparison(Comparison {
            left: substitute_expr(env, &comparison.left, variables),
            right: substitute_expr(env, &comparison.right, variables),
            ..*comparison
        })),
        Node::Compound(type_, parts) => {
            let parts = parts
                .iter()
                .map(|part| substitute(env, part, variables))
                .collect();
            Rc::new(Node::Compound(*type_, parts))
        }
        &Node::Predicate(predicate) => {
            let predicate: id =
                msg![env; predicate predicateWithSubstitutionVariables:variables];
            retain(env, predicate);
            Rc::new(Node::Predicate(predicate))
        }
        Node::Constant(_) | Node::Block(_) => node.clone(),
    }
}

fn substitute_expr(env: &mut Environment, expr: &Rc<Expr>, variables: id) -> Rc<Expr> {
    match &**expr {
        Expr::Variable(name) => {
            let value = variable(env, name, variables);
            if value == nil {
                return expr.clone();
            }
            retain(env, value);
            Rc::new(Expr::Constant(value))
        }
        Expr::Aggregate(parts) => {
            let parts = parts
                .iter()
                .map(|part| substitute_expr(env, part, variables))
                .collect();
            Rc::new(Expr::Aggregate(parts))
        }
        Expr::Function(name, parts) => {
            let parts = parts
                .iter()
                .map(|part| substitute_expr(env, part, variables))
                .collect();
            Rc::new(Expr::Function(name.clone(), parts))
        }
        _ => expr.clone(),
    }
}

fn variable(env: &mut Environment, name: &str, variables: id) -> id {
    if variables == nil {
        return nil;
    }
    let name = ns_string::from_rust_string(env, name.to_string());
    let value: id = msg![env; variables objectForKey:name];
    release(env, name);
    value
}

// MARK: - Evaluation

fn is_kind_of(env: &mut Environment, object: id, class: &str) -> bool {
    if object == nil {
        return false;
    }
    let class = env.objc.get_known_class(class, &mut env.mem);
    msg![env; object isKindOfClass:class]
}

fn is_collection(env: &mut Environment, object: id) -> bool {
    ["NSArray", "NSSet", "NSDictionary"]
        .into_iter()
        .any(|class| is_kind_of(env, object, class))
}

/// The objects in a collection. Any other object stands for itself.
fn elements(env: &mut Environment, object: id) -> Vec<id> {
    if object == nil {
        return Vec::new();
    }
    if !is_collection(env, object) {
        return vec![object];
    }
    let mut objects = Vec::new();
    let enumerator: id = msg![env; object objectEnumerator];
    loop {
        let next: id = msg![env; enumerator nextObject];
        if next == nil {
            return objects;
        }
        objects.push(next);
    }
}

fn evaluate(env: &mut Environment, node: &Node, object: id, variables: id) -> bool {
    match node {
        Node::Constant(value) => *value,
        Node::Comparison(comparison) => compare(env, comparison, object, variables),
        Node::Compound(NSNotPredicateType, parts) => !parts
            .iter()
            .any(|part| evaluate(env, part, object, variables)),
        Node::Compound(NSOrPredicateType, parts) => parts
            .iter()
            .any(|part| evaluate(env, part, object, variables)),
        Node::Compound(_, parts) => parts
            .iter()
            .all(|part| evaluate(env, part, object, variables)),
        &Node::Predicate(predicate) => {
            if variables == nil {
                msg![env; predicate evaluateWithObject:object]
            } else {
                msg![env; predicate evaluateWithObject:object substitutionVariables:variables]
            }
        }
        &Node::Block(block) => {
            // The function is the fourth word of the block literal.
            let invoke: u32 = env.mem.read(block.cast::<u32>() + 3);
            let invoke = GuestFunction::from_addr_with_thumb_bit(invoke);
            let result: u8 = invoke.call_from_host(env, (block, object, variables));
            result != 0
        }
    }
}

fn compare(env: &mut Environment, comparison: &Comparison, object: id, variables: id) -> bool {
    let left = value_of(env, &comparison.left, object, variables);
    let right = value_of(env, &comparison.right, object, variables);
    let (operator, options) = (comparison.operator, comparison.options);
    match comparison.modifier {
        NSAllPredicateModifier => elements(env, left)
            .into_iter()
            .all(|left| compare_values(env, left, operator, right, options)),
        NSAnyPredicateModifier => elements(env, left)
            .into_iter()
            .any(|left| compare_values(env, left, operator, right, options)),
        _ => compare_values(env, left, operator, right, options),
    }
}

/// The text of a string with the differences removed that don't count.
fn folded(env: &mut Environment, string: id, options: NSComparisonPredicateOptions) -> String {
    let mut text = ns_string::to_rust_string(env, string).into_owned();
    if options & NSDiacriticInsensitivePredicateOption != 0 {
        text = strip_diacritics(&text);
    }
    if options & NSCaseInsensitivePredicateOption != 0 {
        text = text.to_lowercase();
    }
    text
}

fn compare_values(
    env: &mut Environment,
    left: id,
    operator: Operator,
    right: id,
    options: NSComparisonPredicateOptions,
) -> bool {
    let strings = is_kind_of(env, left, "NSString") && is_kind_of(env, right, "NSString");
    match operator {
        Operator::Equal | Operator::NotEqual => {
            let equal = if left == right {
                true
            } else if left == nil || right == nil {
                false
            } else if strings && options != 0 {
                folded(env, left, options) == folded(env, right, options)
            } else {
                msg![env; left isEqual:right]
            };
            equal == (operator == Operator::Equal)
        }
        Operator::Less
        | Operator::LessOrEqual
        | Operator::Greater
        | Operator::GreaterOrEqual => {
            // Nothing is less or greater than nil.
            let Some(order) = order(env, left, right, strings, options) else {
                return false;
            };
            match operator {
                Operator::Less => order < 0,
                Operator::LessOrEqual => order <= 0,
                Operator::Greater => order > 0,
                _ => order >= 0,
            }
        }
        Operator::Between => {
            let &[lower, upper] = &elements(env, right)[..] else {
                return false;
            };
            compare_values(env, left, Operator::GreaterOrEqual, lower, options)
                && compare_values(env, left, Operator::LessOrEqual, upper, options)
        }
        Operator::In => contains(env, right, left, options),
        Operator::Contains => contains(env, left, right, options),
        Operator::Selector(selector) => {
            left != nil && msg_send::<u8, _>(env, (left, selector, right)) != 0
        }
        _ if !strings => false,
        Operator::BeginsWith => {
            folded(env, left, options).starts_with(&folded(env, right, options))
        }
        Operator::EndsWith => folded(env, left, options).ends_with(&folded(env, right, options)),
        Operator::Matches | Operator::Like => {
            // The case of a pattern matters: \D isn't \d.
            let accents = options & NSDiacriticInsensitivePredicateOption;
            let text = folded(env, left, accents);
            let pattern = folded(env, right, accents);
            let pattern = if operator == Operator::Like {
                like_pattern(&pattern)
            } else {
                pattern
            };
            matches_fully(
                &pattern,
                &text,
                IcuRegexFlags {
                    case_insensitive: options & NSCaseInsensitivePredicateOption != 0,
                    comments: false,
                    dot_all: operator == Operator::Like,
                    multiline: false,
                    literal: false,
                },
            )
        }
    }
}

fn matches_fully(pattern: &str, text: &str, flags: IcuRegexFlags) -> bool {
    match compile(&format!("\\A(?:{pattern})\\z"), flags) {
        Ok(regex) => captures_from(&regex, text, 0).is_some(),
        Err(error) => {
            log!("Warning: NSPredicate: bad pattern {:?}: {}", pattern, error);
            false
        }
    }
}

/// `?` stands for one character and `*` for any number of them.
fn like_pattern(pattern: &str) -> String {
    let mut result = String::new();
    let mut chars = pattern.chars();
    while let Some(char) = chars.next() {
        match char {
            '?' => result.push('.'),
            '*' => result.push_str(".*"),
            '\\' => {
                let escaped = chars.next().unwrap_or('\\').to_string();
                result.push_str(&regex::escape(&escaped));
            }
            _ => result.push_str(&regex::escape(&char.to_string())),
        }
    }
    result
}

fn contains(
    env: &mut Environment,
    container: id,
    value: id,
    options: NSComparisonPredicateOptions,
) -> bool {
    if is_kind_of(env, container, "NSString") {
        return is_kind_of(env, value, "NSString")
            && folded(env, container, options).contains(&folded(env, value, options));
    }
    if value == nil || !is_collection(env, container) {
        return false;
    }
    elements(env, container)
        .into_iter()
        .any(|element| compare_values(env, element, Operator::Equal, value, options))
}

fn order(
    env: &mut Environment,
    left: id,
    right: id,
    strings: bool,
    options: NSComparisonPredicateOptions,
) -> Option<NSComparisonResult> {
    if left == nil || right == nil {
        return None;
    }
    if strings && options != 0 {
        let (left, right) = (folded(env, left, options), folded(env, right, options));
        return Some(left.encode_utf16().cmp(right.encode_utf16()) as NSComparisonResult);
    }
    // -compare: only accepts the same kind of object.
    for class in ["NSString", "NSNumber", "NSDate"] {
        if is_kind_of(env, left, class) != is_kind_of(env, right, class) {
            return None;
        }
    }
    let selector = env
        .objc
        .register_host_selector("compare:".to_string(), &mut env.mem);
    let responds: bool = msg![env; left respondsToSelector:selector];
    responds.then(|| msg![env; left compare:right])
}

/// The value of an expression, autoreleased or nil.
fn value_of(env: &mut Environment, expr: &Expr, object: id, variables: id) -> id {
    match expr {
        Expr::Evaluated => object,
        Expr::Constant(value) => *value,
        Expr::Variable(name) => variable(env, name, variables),
        Expr::KeyPath(path) => {
            if object == nil {
                return nil;
            }
            let path = ns_string::from_rust_string(env, path.clone());
            autorelease(env, path);
            msg![env; object valueForKeyPath:path]
        }
        Expr::Aggregate(parts) => {
            let mut values = Vec::new();
            for part in parts {
                let mut value = value_of(env, part, object, variables);
                if value == nil {
                    value = msg_class![env; NSNull null];
                }
                values.push(retain(env, value));
            }
            let array = ns_array::from_vec(env, values);
            autorelease(env, array)
        }
        Expr::Function(name, parts) => {
            let arguments: Vec<id> = parts
                .iter()
                .map(|part| value_of(env, part, object, variables))
                .collect();
            call_function(env, name, &arguments)
        }
    }
}

fn is_float(env: &mut Environment, number: id) -> bool {
    let encoding: ConstPtr<u8> = msg![env; number objCType];
    matches!(env.mem.read(encoding), b'f' | b'd')
}

/// The functions of `+expressionForFunction:arguments:`.
/// https://developer.apple.com/documentation/foundation/nsexpression/init(forfunction:arguments:)
fn call_function(env: &mut Environment, name: &str, arguments: &[id]) -> id {
    // A format string can leave out the colon.
    match (name.trim_end_matches(':'), arguments) {
        ("now", []) => msg_class![env; NSDate date],
        ("random", []) => {
            let value: f64 = f64::from(crate::libc::stdlib::arc4random(env)) / 4294967296.0;
            msg_class![env; NSNumber numberWithDouble:value]
        }
        ("uppercase", &[string]) => msg![env; string uppercaseString],
        ("lowercase", &[string]) => msg![env; string lowercaseString],
        ("length", &[string]) => {
            let length: NSUInteger = msg![env; string length];
            msg_class![env; NSNumber numberWithUnsignedInt:length]
        }
        ("count", &[collection]) => {
            let count: NSUInteger = msg![env; collection count];
            msg_class![env; NSNumber numberWithUnsignedInt:count]
        }
        ("valueForKeyPath", &[object, path]) => msg![env; object valueForKeyPath:path],
        ("objectFrom:withIndex", &[collection, index]) => {
            if is_kind_of(env, collection, "NSDictionary") {
                return msg![env; collection objectForKey:index];
            }
            let count: NSUInteger = msg![env; collection count];
            let index = if is_kind_of(env, index, "NSNumber") {
                let index: NSInteger = msg![env; index integerValue];
                index
            } else {
                // FIRST, LAST or SIZE
                match &*ns_string::to_rust_string(env, index) {
                    "FIRST" => 0,
                    "LAST" => count as NSInteger - 1,
                    _ => return msg_class![env; NSNumber numberWithUnsignedInt:count],
                }
            };
            if index < 0 || index as NSUInteger >= count {
                return nil;
            }
            msg![env; collection objectAtIndex:(index as NSUInteger)]
        }
        ("FUNCTION", &[object, selector, ref arguments @ ..]) => {
            let selector = ns_string::to_rust_string(env, selector).into_owned();
            let selector = env.objc.register_host_selector(selector, &mut env.mem);
            match *arguments {
                [] => msg![env; object performSelector:selector],
                [first] => msg![env; object performSelector:selector withObject:first],
                [first, second, ..] => {
                    msg![env; object performSelector:selector withObject:first withObject:second]
                }
            }
        }
        (name, arguments) => number_function(env, name, arguments),
    }
}

fn number_function(env: &mut Environment, name: &str, arguments: &[id]) -> id {
    // sum:({1, 2}) and sum(1, 2) are the same.
    let mut numbers = Vec::new();
    for &argument in arguments {
        numbers.extend(elements(env, argument));
    }
    let mut floating = false;
    let mut values: Vec<f64> = Vec::new();
    let mut integers: Vec<i64> = Vec::new();
    for number in numbers {
        if !is_kind_of(env, number, "NSNumber") {
            return nil;
        }
        floating |= is_float(env, number);
        values.push(msg![env; number doubleValue]);
        integers.push(msg![env; number longLongValue]);
    }
    let integer = match (name, &integers[..]) {
        _ if floating => None,
        ("sum", integers) => integers.iter().try_fold(0i64, |a, &b| a.checked_add(b)),
        ("add:to", &[a, b]) => a.checked_add(b),
        ("from:subtract", &[a, b]) => a.checked_sub(b),
        ("multiply:by", &[a, b]) => a.checked_mul(b),
        ("divide:by", &[a, b]) => a.checked_div(b),
        ("modulus:by", &[a, b]) => a.checked_rem(b),
        ("min", integers) => integers.iter().copied().min(),
        ("max", integers) => integers.iter().copied().max(),
        ("abs", &[a]) => a.checked_abs(),
        ("negate", &[a]) => a.checked_neg(),
        _ => None,
    };
    if let Some(value) = integer {
        return msg_class![env; NSNumber numberWithLongLong:value];
    }
    let value = match (name, &values[..]) {
        ("sum", values) => values.iter().sum(),
        ("average", values) if !values.is_empty() => {
            values.iter().sum::<f64>() / values.len() as f64
        }
        ("min", values) if !values.is_empty() => values.iter().copied().fold(f64::MAX, f64::min),
        ("max", values) if !values.is_empty() => values.iter().copied().fold(f64::MIN, f64::max),
        ("add:to", &[a, b]) => a + b,
        ("from:subtract", &[a, b]) => a - b,
        ("multiply:by", &[a, b]) => a * b,
        ("divide:by", &[a, b]) => a / b,
        ("modulus:by", &[a, b]) => a % b,
        ("raise:toPower", &[a, b]) => a.powf(b),
        ("abs", &[a]) => a.abs(),
        ("negate", &[a]) => -a,
        ("sqrt", &[a]) => a.sqrt(),
        ("exp", &[a]) => a.exp(),
        ("ln", &[a]) => a.ln(),
        ("log", &[a]) => a.log10(),
        ("floor", &[a]) => a.floor(),
        ("ceiling", &[a]) => a.ceil(),
        ("trunc", &[a]) => a.trunc(),
        _ => {
            log!("Warning: NSExpression: unknown function {:?}", name);
            return nil;
        }
    };
    msg_class![env; NSNumber numberWithDouble:value]
}

// MARK: - Description

fn describe_node(env: &mut Environment, node: &Node) -> String {
    match node {
        Node::Constant(true) => "TRUEPREDICATE".to_string(),
        Node::Constant(false) => "FALSEPREDICATE".to_string(),
        Node::Comparison(comparison) => {
            let modifier = match comparison.modifier {
                NSAllPredicateModifier => "ALL ",
                NSAnyPredicateModifier => "ANY ",
                _ => "",
            };
            let operator = match comparison.operator {
                Operator::Selector(selector) => selector.as_str(&env.mem).to_string(),
                operator => OPERATORS
                    .iter()
                    .find(|&&(other, _, _)| other == operator)
                    .map_or("", |&(_, _, name)| name)
                    .to_string(),
            };
            let mut options = String::new();
            for (option, letter) in [
                (NSCaseInsensitivePredicateOption, 'c'),
                (NSDiacriticInsensitivePredicateOption, 'd'),
                (NSNormalizedPredicateOption, 'n'),
            ] {
                if comparison.options & option != 0 {
                    options.push(letter);
                }
            }
            if !options.is_empty() {
                options = format!("[{options}]");
            }
            let left = describe_expr(env, &comparison.left);
            let right = describe_expr(env, &comparison.right);
            format!("{modifier}{left} {operator}{options} {right}")
        }
        Node::Compound(type_, parts) => {
            let parts: Vec<String> = parts
                .iter()
                .map(|part| {
                    let text = describe_node(env, part);
                    let nested = match **part {
                        Node::Compound(..) => true,
                        Node::Predicate(predicate) => {
                            is_kind_of(env, predicate, "NSCompoundPredicate")
                        }
                        _ => false,
                    };
                    if nested {
                        format!("({text})")
                    } else {
                        text
                    }
                })
                .collect();
            match *type_ {
                NSNotPredicateType => format!("NOT {}", parts.concat()),
                _ if parts.is_empty() && *type_ == NSOrPredicateType => {
                    "FALSEPREDICATE".to_string()
                }
                _ if parts.is_empty() => "TRUEPREDICATE".to_string(),
                NSOrPredicateType => parts.join(" OR "),
                _ => parts.join(" AND "),
            }
        }
        &Node::Predicate(predicate) => {
            let format: id = msg![env; predicate predicateFormat];
            ns_string::to_rust_string(env, format).into_owned()
        }
        Node::Block(block) => format!("BLOCKPREDICATE({:#x})", block.to_bits()),
    }
}

fn describe_expr(env: &mut Environment, expr: &Expr) -> String {
    let mut list = |parts: &[Rc<Expr>]| {
        let parts: Vec<String> = parts.iter().map(|part| describe_expr(env, part)).collect();
        parts.join(", ")
    };
    match expr {
        Expr::Evaluated => "SELF".to_string(),
        Expr::Constant(id) if *id == nil => "nil".to_string(),
        &Expr::Constant(value) => {
            let description: id = msg![env; value description];
            let text = ns_string::to_rust_string(env, description).into_owned();
            if is_kind_of(env, value, "NSString") {
                format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                text
            }
        }
        Expr::KeyPath(path) => format::quoted_key_path(path),
        Expr::Variable(name) => format!("${name}"),
        Expr::Aggregate(parts) => format!("{{{}}}", list(parts)),
        Expr::Function(name, parts) => format!("{name}({})", list(parts)),
    }
}
