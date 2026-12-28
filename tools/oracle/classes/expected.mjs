// TypeScript の構文木から、クラス名の書かれた範囲を求める。`src/classes/values.rs` と同じ決まりを、
// 字句でなく木の上で書いたもの。範囲は UTF-16 で数える。
import ts from 'typescript';

const K = ts.SyntaxKind;
const join = new Set(['clsx', 'classnames', 'classNames', 'cx', 'cn', 'twMerge', 'twJoin']);
const keeping = new Set(['trim', 'trimStart', 'trimEnd', 'join', 'filter', 'flat', 'split', 'concat']);

// 値の使われ方。文字列がクラス名か、配列の要素、オブジェクトの値。`keys` は、キーがクラス名か。
const Class = { text: true, keys: true };
Class.element = Class;
Class.field = () => Class;
const slots = { field: () => Class };
const Slotted = { text: true, element: Class, field: () => Class };
const config = (isTv) => {
  const leaf = isTv ? Slotted : Class;
  const compound = { field: (key) => (key === 'class' || key === 'className' ? leaf : undefined) };
  const fields = {
    __proto__: null,
    base: leaf,
    variants: { field: () => ({ field: () => leaf }) },
    compoundVariants: { element: compound },
    ...(isTv && { slots, compoundSlots: { element: compound } }),
  };
  return { field: (key) => fields[key] };
};
const Base = { text: true, element: Class, field: config(false).field };

const argumentRole = (name, at) => {
  if (join.has(name)) return Class;
  if (name === 'cva') return [Base, config(false)][at];
  if (name === 'tv') return [config(true)][at];
  return undefined;
};

const unwrap = (node) => {
  while (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)
    || ts.isSatisfiesExpression(node) || ts.isNonNullExpression(node)) node = node.expression;
  return node;
};

const isSpace = (character) => /[\t\n\f\r ]/.test(character);

/// `node` より後ろの文字とつながった単語を切る。`fromStart` なら前の文字と。
function cut(text, lists, fromStart) {
  return lists.flatMap((list) => {
    if (list.isName) return [];
    const [start, end] = list.range;
    const isHole = (at) => list.holes.some(([from, to]) => from <= at && at < to);
    let at;
    if (fromStart) {
      for (at = start; at < end && (isHole(at) || !isSpace(text[at])); at++);
    } else {
      for (at = end; at > start && (isHole(at - 1) || !isSpace(text[at - 1])); at--);
    }
    const isCut = ({ range }) => (fromStart ? range[1] <= at : range[0] >= at);
    const inner = [
      ...cut(text, list.inner.filter(isCut), fromStart), ...list.inner.filter((one) => !isCut(one)),
    ];
    if (at === (fromStart ? end : start)) return inner;
    const range = fromStart ? [at, end] : [start, at];
    const holes = list.holes.filter(([from, to]) => range[0] <= from && to <= range[1]);
    return [{ ...list, range, holes, inner }];
  });
}

/// `node` の値の、クラス名の書かれた範囲。
function value(node, role, file) {
  if (!role) return [];
  const { text } = file;
  const next = (inner, as = role) => value(inner, as, file);
  const list = (inner, extra) => ({
    range: [inner.getStart(file) + 1, inner.end - 1], holes: [], inner: [], isName: false, ...extra,
  });
  const name = (inner) => ({ ...list(inner), range: [inner.getStart(file), inner.end], isName: true });
  node = unwrap(node);
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return role.text ? [list(node)] : [];
  if (ts.isTemplateExpression(node)) {
    if (!role.text) return [];
    const holes = [];
    let before = node.head;
    const inner = node.templateSpans.flatMap((span) => {
      const hole = [before.end - 2, span.literal.getStart(file) + 1];
      holes.push(hole);
      before = span.literal;
      const [left, right] = [text[hole[0] - 1], text[hole[1]]];
      const isJoined = (character) => character !== '`' && !isSpace(character);
      let found = next(span.expression, Class);
      if (isJoined(left)) found = cut(text, found, true);
      if (isJoined(right)) found = cut(text, found, false);
      return found;
    });
    return [list(node, { holes, inner })];
  }
  if (ts.isConditionalExpression(node)) return [...next(node.whenTrue), ...next(node.whenFalse)];
  if (ts.isBinaryExpression(node)) {
    const { left, right } = node;
    switch (node.operatorToken.kind) {
      case K.BarBarToken: case K.QuestionQuestionToken: return [...next(left), ...next(right)];
      case K.AmpersandAmpersandToken: case K.CommaToken: return next(right);
      case K.PlusToken: return [...cut(text, next(left), false), ...cut(text, next(right), true)];
      default: return [];
    }
  }
  if (ts.isArrayLiteralExpression(node)) {
    // `...` の後ろも、要素と同じ所に書くので、同じに読む。
    return node.elements.flatMap((item) => next(ts.isSpreadElement(item) ? item.expression : item, role.element));
  }
  if (ts.isObjectLiteralExpression(node)) {
    return node.properties.flatMap((property) => {
      if (ts.isSpreadAssignment(property)) return next(property.expression);
      if (ts.isShorthandPropertyAssignment(property)) return role.keys ? [name(property.name)] : [];
      if (!ts.isPropertyAssignment(property)) return [];
      const key = property.name;
      if (role.keys) {
        if (ts.isStringLiteral(key)) return [list(key)];
        if (ts.isIdentifier(key)) return [name(key)];
        return ts.isComputedPropertyName(key) ? next(key.expression) : [];
      }
      const field = ts.isStringLiteral(key) || ts.isIdentifier(key) ? key.text : '';
      return next(property.initializer, role.field?.(field));
    });
  }
  if (ts.isArrowFunction(node)) return ts.isBlock(node.body) ? [] : next(node.body);
  if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)) {
    const { name: method, expression } = node.expression;
    if (!keeping.has(method.text) || ts.isObjectLiteralExpression(unwrap(expression))) return [];
    const [first] = node.arguments;
    const joinsWithSpace = node.arguments.length === 1 && ts.isStringLiteralLike(first) && /^\s+$/.test(first.text);
    return method.text !== 'join' || joinsWithSpace ? next(expression) : [];
  }
  if (ts.isElementAccessExpression(node)) {
    const inner = unwrap(node.expression);
    if (role !== Class && !ts.isArrayLiteralExpression(inner)) return [];
    if (ts.isArrayLiteralExpression(inner)) return next(inner);
    if (!ts.isObjectLiteralExpression(inner)) return [];
    return inner.properties.flatMap((property) => (ts.isPropertyAssignment(property) ? next(property.initializer) : []));
  }
  return [];
}

const attributeName = (name) => (ts.isJsxNamespacedName(name) ? `${name.namespace.text}:${name.name.text}` : name.text);

/// `file` の中の、関数の引数と JSX の属性。`role` があれば、式の全体も。
export function expected(file, role) {
  const found = [];
  // 生成されたコードには、再帰できないほど深いものがある。
  const waiting = [file];
  while (waiting.length) {
    const node = waiting.pop();
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && !node.questionDotToken) {
      node.arguments.forEach((item, at) => {
        const inner = ts.isSpreadElement(item) ? item.expression : item;
        found.push(...value(inner, argumentRole(node.expression.text, at), file));
      });
    } else if (ts.isJsxAttribute(node) && node.initializer
      && ['class', 'className', 'class:list'].includes(attributeName(node.name))) {
      const { initializer } = node;
      if (ts.isStringLiteral(initializer)) {
        found.push({ range: [initializer.getStart(file) + 1, initializer.end - 1], holes: [], inner: [], isName: false });
      } else if (ts.isJsxExpression(initializer) && initializer.expression) {
        found.push(...value(initializer.expression, Class, file));
      }
    }
    ts.forEachChild(node, (child) => void waiting.push(child));
  }
  if (role) {
    const [statement] = file.statements;
    if (statement && ts.isExpressionStatement(statement)) found.push(...value(statement.expression, role, file));
  }
  const flat = (lists) => lists.flatMap((list) => [list, ...flat(list.inner)]);
  return flat(found).map(({ range, holes, isName }) => [range, holes, isName]);
}

export { Class };
