import { against, OWN, paramsOf, policies, type Condition, type Policy } from "./gate";
import { paths, typeDefs } from "./ontology";
import type { Sql } from "./sql";

// What a model must know of a store before it can ask it anything: the words
// of the ontology, and the actions there are. It is told what things are
// called and not what is so, and of a policy not when it holds.

export interface Words {
  types: { name: string; description?: string }[];
  /** `kind`: that of the value, or the type of entity a ref points to. */
  predicates: { name: string; of: string; kind: string; many: boolean; ref: boolean }[];
  paths: { name: string; from: string; to: string; description: string }[];
  /**
   * `writes`: what a policy lets the action write, as "assert $target.status".
   * `must`: the params without which it is denied, or may be: see `judge`.
   */
  actions: { name: string; params: string[]; must: string[]; writes: string[]; jobs: string[] }[];
}

/** Whether a policy cannot do without what this looks at: see `judge`. */
const needs = (p: Policy, c: Condition) => p.effect !== "allow" || c.op === "ne" || c.op === "absent";

export function wordsFor(sql: Sql): Words {
  const about = typeDefs(sql);
  const all = policies(sql);
  const named = new Set(all.map((p) => p.action).filter((name) => name !== "*" && !OWN.has(name)));
  const actions = [...named].map((name) => {
    const its = all.filter((p) => p.action === name || p.action === "*");
    const said = its.flatMap((p) => [...p.when!, ...(p.by ?? [])].map((c) => ({ params: paramsOf([c.subject, against(c)]), must: needs(p, c) })));
    const effects = its.flatMap((p) => p.effects ?? []);
    const must = [...new Set(said.flatMap((s) => (s.must ? s.params : [])))];
    return {
      name,
      params: [...new Set([...must, ...said.flatMap((s) => s.params), ...paramsOf(effects.map((e) => e.subject))])],
      must,
      writes: [...new Set(effects.map((e) => `${e.op} ${e.subject}${e.predicate === undefined ? "" : `.${e.predicate}`}`))],
      jobs: [...new Set(its.flatMap((p) => p.jobs ?? []))],
    };
  });
  return {
    types: sql.all<{ name: string }>("SELECT name FROM types ORDER BY name").map(({ name }) => ({ name, ...(about[name]?.description !== undefined && { description: about[name].description }) })),
    predicates: sql
      .all<{ name: string; domain: string; kind: string; range: string | null; cardinality: string }>("SELECT name, domain, kind, range, cardinality FROM predicates ORDER BY domain, name")
      .map((p) => ({ name: p.name, of: p.domain, kind: p.range ?? p.kind, many: p.cardinality === "many", ref: p.kind === "ref" })),
    paths: Object.entries(paths(sql)).map(([name, p]) => ({ name, from: p.from, to: p.to, description: p.description })),
    actions,
  };
}
