/** Checks JSON against achievement-database/schema.json. The usual libraries
 * make a program from the schema, which Workers don't allow. This knows only
 * the words that the schema uses, and refuses to work with others.
 * https://json-schema.org/draft/2020-12/json-schema-validation */

type Schema = Record<string, any>;

const KNOWN = new Set(
    `$schema $defs $ref title description type const enum pattern minLength maxLength minimum
     maximum properties required additionalProperties propertyNames minProperties items`.split(/\s+/),
);

function typeOf(value: unknown): string {
    if (value === null) return "null";
    if (Array.isArray(value)) return "array";
    if (typeof value === "number") return Number.isInteger(value) ? "integer" : "number";
    return typeof value;
}

/** Returns what is wrong, or null. */
export function validate(value: any, schema: Schema, root = schema, path = "file"): string | null {
    for (const word of Object.keys(schema)) {
        if (!KNOWN.has(word)) throw new Error(`The schema has an unknown word: ${word}`);
    }
    if (schema.$ref) {
        const target = schema.$ref.replace("#/$defs/", "");
        return validate(value, root.$defs[target], root, path);
    }
    const type = typeOf(value);
    if (schema.type && type !== schema.type && !(type === "integer" && schema.type === "number")) {
        return `${path}: must be of the type ${schema.type}`;
    }
    if ("const" in schema && value !== schema.const) return `${path}: must be ${schema.const}`;
    if (schema.enum && !schema.enum.includes(value)) {
        return `${path}: must be one of ${schema.enum.join(", ")}`;
    }
    if (type === "string") {
        const length = [...value].length;
        if (length < (schema.minLength ?? 0)) return `${path}: is too short`;
        if (length > (schema.maxLength ?? Infinity)) return `${path}: is too long`;
        if (value.includes("\0")) return `${path}: has a character that isn't allowed`;
        if (schema.pattern && !new RegExp(schema.pattern, "u").test(value)) {
            return `${path}: must match ${schema.pattern}`;
        }
    }
    if (type === "integer" || type === "number") {
        if (value < (schema.minimum ?? -Infinity)) return `${path}: is too small`;
        if (value > (schema.maximum ?? Infinity)) return `${path}: is too large`;
    }
    if (type === "array" && schema.items) {
        for (const [index, item] of value.entries()) {
            const problem = validate(item, schema.items, root, `${path}/${index}`);
            if (problem) return problem;
        }
    }
    if (type === "object") {
        const names = Object.keys(value);
        for (const name of schema.required ?? []) {
            if (!Object.hasOwn(value, name)) return `${path}: needs "${name}"`;
        }
        if (names.length < (schema.minProperties ?? 0)) return `${path}: is empty`;
        for (const name of names) {
            const known = Object.hasOwn(schema.properties ?? {}, name);
            const part = known ? schema.properties[name] : schema.additionalProperties;
            if (part === false) return `${path}: "${name}" isn't known`;
            const problem =
                (schema.propertyNames &&
                    validate(name, schema.propertyNames, root, `${path}/${name}`)) ||
                (part && validate(value[name], part, root, `${path}/${name}`));
            if (problem) return problem;
        }
    }
    return null;
}

/** What a schema can't say. */
export function checkMetadata(data: any, schema: Schema): string | null {
    const problem = validate(data, schema);
    if (problem) return problem;
    for (const [name, service] of Object.entries<any>(data.services)) {
        for (const kind of ["achievements", "leaderboards"]) {
            const ids = (service[kind] ?? []).map((entry: any) => entry.id);
            if (new Set(ids).size !== ids.length) return `${name}: two ${kind} have the same id`;
        }
    }
    return null;
}
