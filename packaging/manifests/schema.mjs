// A small JSON Schema (draft-07) checker: only the keywords that the four published schemas in
// `schemas/` use. An unknown keyword is an error, so a newer schema cannot be half-checked unnoticed.
const NOTES = new Set(["$id", "$schema", "description", "title", "default", "examples", "definitions"]);

const TYPES = {
  string: (v) => typeof v === "string",
  number: (v) => typeof v === "number",
  integer: (v) => Number.isInteger(v),
  boolean: (v) => typeof v === "boolean",
  null: (v) => v === null,
  array: (v) => Array.isArray(v),
  object: (v) => isObject(v),
};

const FORMATS = {
  uri: (v) => URL.canParse(v),
  date: (v) => /^\d{4}-\d{2}-\d{2}$/.test(v),
  regex: (v) => {
    try {
      return Boolean(new RegExp(v));
    } catch {
      return false;
    }
  },
};

function isObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Returns a list of problems; empty means that the value is valid. */
export function checkSchema(root, value) {
  return check(root, root, value, "$");
}

function check(root, schema, value, at) {
  if (schema === true) return [];
  if (schema === false) return [`${at}: not allowed`];
  const errors = [];
  const bad = (message) => errors.push(`${at}: ${message}`);
  const ok = (sub, v = value, path = at) => check(root, sub, v, path).length === 0;
  const text = typeof value === "string";
  const list = Array.isArray(value);

  for (const [keyword, rule] of Object.entries(schema)) {
    if (NOTES.has(keyword) || keyword === "then") continue;
    switch (keyword) {
      case "$ref":
        errors.push(...check(root, resolve(root, rule), value, at));
        break;
      case "type":
        if (![rule].flat().some((name) => TYPES[name](value))) bad(`must be ${[rule].flat().join(" or ")}`);
        break;
      case "enum":
        if (!rule.includes(value)) bad(`must be one of ${rule.join(", ")}`);
        break;
      case "const":
        if (value !== rule) bad(`must be ${JSON.stringify(rule)}`);
        break;
      case "pattern":
        if (text && !new RegExp(rule).test(value)) bad(`does not match ${rule}`);
        break;
      case "format":
        if (!FORMATS[rule]) throw new Error(`unsupported format ${rule}`);
        if (text && !FORMATS[rule](value)) bad(`is not a ${rule}`);
        break;
      case "minLength":
        if (text && value.length < rule) bad(`is shorter than ${rule}`);
        break;
      case "maxLength":
        if (text && value.length > rule) bad(`is longer than ${rule}`);
        break;
      case "minimum":
        if (typeof value === "number" && value < rule) bad(`is less than ${rule}`);
        break;
      case "maximum":
        if (typeof value === "number" && value > rule) bad(`is more than ${rule}`);
        break;
      case "minItems":
        if (list && value.length < rule) bad(`has fewer than ${rule} items`);
        break;
      case "maxItems":
        if (list && value.length > rule) bad(`has more than ${rule} items`);
        break;
      case "uniqueItems":
        if (rule && list && new Set(value.map((v) => JSON.stringify(v))).size !== value.length) {
          bad("has equal items");
        }
        break;
      case "items":
        if (list) value.forEach((v, i) => errors.push(...check(root, rule, v, `${at}[${i}]`)));
        break;
      case "required":
        if (isObject(value)) {
          for (const name of rule) if (!Object.hasOwn(value, name)) bad(`lacks ${name}`);
        }
        break;
      case "properties":
      case "patternProperties":
      case "additionalProperties":
        break;
      case "not":
        if (ok(rule)) bad("matches a forbidden form");
        break;
      case "anyOf":
        if (!rule.some((sub) => ok(sub))) bad("matches none of the allowed forms");
        break;
      case "oneOf":
        if (rule.filter((sub) => ok(sub)).length !== 1) bad("does not match exactly one allowed form");
        break;
      case "if":
        if (schema.then !== undefined && ok(rule)) errors.push(...check(root, schema.then, value, at));
        break;
      default:
        throw new Error(`unsupported schema keyword ${keyword}`);
    }
  }

  if (isObject(value)) {
    const named = schema.properties ?? {};
    const patterns = Object.entries(schema.patternProperties ?? {});
    for (const [name, item] of Object.entries(value)) {
      const rules = patterns.filter(([p]) => new RegExp(p).test(name)).map(([, sub]) => sub);
      if (Object.hasOwn(named, name)) rules.push(named[name]);
      if (rules.length === 0 && schema.additionalProperties !== undefined) {
        rules.push(schema.additionalProperties);
      }
      for (const sub of rules) errors.push(...check(root, sub, item, `${at}.${name}`));
    }
  }
  return errors;
}

function resolve(root, ref) {
  const target = ref.startsWith("#/")
    ? ref.slice(2).split("/").reduce((node, key) => node?.[key], root)
    : undefined;
  if (target === undefined) throw new Error(`unresolved $ref ${ref}`);
  return target;
}
