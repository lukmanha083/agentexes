import { assertFact, believedAt, nextChange, type FactInput } from "./facts";
import { holds } from "./gate";
import { renamed } from "./merge";
import { checkField, createEntity, event, lifetime, type EventDef } from "./ontology";
import { canonical, Rejected, type Sql, type Tx } from "./sql";

// An event is something that happened, said once and whole: an order placed,
// with its customer and its amount. The ontology says what fields it has,
// what must be so for it to happen, and what facts it makes. It is written
// by its name in place of a predicate, about the entity its `about` names,
// with its fields as the value: as an assert, or as a claim to be confirmed.

export type Fields = Record<string, unknown>;

/** The fields of an event, after the checks that need no other fact. */
export function checkEvent(sql: Sql, def: EventDef, f: FactInput): Fields {
  const wrong = (message: string) => new Rejected("ontology", `event "${f.predicate}": ${message}`);
  if (f.validTo != null) throw wrong("it happens at a time and has no end");
  if (f.value === null || typeof f.value !== "object" || Array.isArray(f.value)) throw wrong("its value is its fields");
  const fields = f.value as Fields;
  for (const name of Object.keys(fields)) if (!Object.hasOwn(def.fields, name)) throw wrong(`it has no field "${name}"`);
  for (const [name, field] of Object.entries(def.fields)) {
    if (fields[name] === undefined) {
      if (field.optional !== true) throw wrong(`the field "${name}" is missing`);
      continue;
    }
    const problem = checkField(sql, field, fields[name]);
    if (problem !== null) throw wrong(`"${name}" ${problem}`);
  }
  // The gate grants by subject, so the subject named must be the one written to.
  if (fields[def.about] !== f.subject) throw wrong(`it is about its "${def.about}", which is not "${f.subject}"`);
  return fields;
}

const fill = (operand: unknown, fields: Fields): unknown =>
  typeof operand === "string" && operand.startsWith("$") ? fields[operand.slice(1)] : operand;

/**
 * Writes the facts of an event, if what it needs is so at its time. Each
 * fact of a predicate of cardinality one holds until the next change that is
 * known already, so an event learned late does not undo what came after it.
 */
export function recordEvent(sql: Sql, tx: Tx, f: FactInput, source: string | null): string[] {
  const def = event(sql, f.predicate)!;
  const fields = checkEvent(sql, def, f);
  const from = f.validFrom ?? tx.at;
  const facts = def.facts
    .map((t) => ({ op: "assert" as const, subject: fill(t.subject, fields) as string, predicate: t.predicate, value: fill(t.value, fields) }))
    .filter((t) => t.subject !== undefined && t.value !== undefined)
    // The definition may name an entity by an id it had before.
    .map((t) => renamed(sql, t));

  // Of an event whose facts are all known already nothing is needed.
  const known = facts.every((t) => believedAt(sql, t.subject, t.predicate, canonical(t.value), from));
  for (const c of known ? [] : (def.when ?? [])) {
    if (holds(sql, c, (operand) => fill(operand, fields), tx.id, from)) continue;
    const value = c.value === undefined ? "" : ` ${JSON.stringify(fill(c.value, fields))}`;
    throw new Rejected("ontology", `event "${f.predicate}" needs "${c.predicate}" of "${fill(c.subject, fields)}" to be ${c.op}${value} at its time`);
  }
  for (const [name, field] of Object.entries(def.fields)) {
    const id = fields[name] as string | undefined;
    if (field.kind === "ref" && field.creates === true && id !== undefined && lifetime(sql, id) === null) {
      createEntity(sql, tx, id, field.type!);
    }
  }
  return facts.map((t) => assertFact(sql, tx, { ...t, validFrom: from, validTo: nextChange(sql, t.subject, t.predicate, from) }, source, true));
}
