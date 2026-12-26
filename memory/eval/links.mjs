// If a name fits two, do the links of what else was said tell which? Written
// by hand: messages where they do, and traps where what is named has nothing
// to do with it. No model, no cost. Start `npx wrangler dev --var ADMIN_TOKEN:eval`, then:
//   node eval/links.mjs [--show yes]
// How far a link may reach is CHOOSE and SUGGEST in src/resolve.ts.

import { args, call } from "./lme.mjs";

const T0 = Date.UTC(2026, 0, 5, 9);
const slug = (s) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-");
const WORLD = {
  customer: ["Maria Chen", "Michael Chen", "Ann Lee", "Anna Lee", "David Rossi", "Sofia Rossi", "Omar Haddad", "Ruby Patel"],
  staff: ["Tom Becker", "Tom Vega", "Lena Fischer", "Lena Shah", "Priya Nair"],
  product: ["Kettle", "Toaster", "Desk lamp", "Headphones", "Ruby ring", "Blender"],
  city: ["Hamburg", "Lyon", "Porto"],
};
const CITY = { "maria-chen": "hamburg", "michael-chen": "lyon", "ann-lee": "lyon", "anna-lee": "porto", "david-rossi": "porto", "sofia-rossi": "hamburg", "omar-haddad": "lyon", "ruby-patel": "porto" };
const ORDERS = [ // number, customer, owner, product
  [2001, "maria-chen", "tom-becker", "kettle"], [2002, "michael-chen", "lena-shah", "toaster"],
  [2003, "ann-lee", "tom-vega", "desk-lamp"], [2004, "anna-lee", "lena-fischer", "headphones"],
  [2005, "david-rossi", "tom-becker", "toaster"], [2006, "sofia-rossi", "lena-shah", "blender"],
  [2007, "omar-haddad", "tom-vega", "kettle"], [2008, "omar-haddad", "lena-fischer", "ruby-ring"],
  [2009, "ruby-patel", "tom-becker", "blender"], [2010, "ruby-patel", "lena-shah", "desk-lamp"],
];
const C = "customer";
const S = "staff";
const ORDER = ["order", "their_order"];
// type (and path), name, text, answer, and the sender if known
const CASES = [
  // The rest of the message settles it.
  [C, "M. Chen", "M. Chen phoned about #2002.", "michael-chen"],
  [C, "Chen", "#2001 is late and Chen is angry.", "maria-chen"],
  [C, "Mr Rossi", "Mr Rossi wants a refund for order 2005.", "david-rossi"],
  [C, "A. Lee", "A. Lee says #2004 never came.", "anna-lee"],
  [C, "Rossi", "Rossi's blender is broken.", "sofia-rossi"],
  [C, "Chen", "Chen returned the kettle.", "maria-chen"],
  [C, "A. Lee", "The headphones of A. Lee crackle.", "anna-lee"],
  [C, "Rossi", "Rossi in Porto moved house.", "david-rossi"],
  [C, "M. Chen", "The parcel for M. Chen goes to Lyon.", "michael-chen"],
  [S, "Tom", "Tom has #2003 on the desk.", "tom-vega"],
  [S, "Lena", "Ask Lena about 2008.", "lena-fischer"],
  [S, "Tom", "Maria Chen says Tom was very kind about her order.", "tom-becker"],
  [S, "Lena", "Sofia Rossi thanks Lena for the help.", "lena-shah"],
  [S, "Tom", "Tom told me about my order, thanks.", "tom-vega", "ann-lee"],
  [S, "Lena", "Lena promised me a call back.", "lena-shah", "michael-chen"],
  [ORDER, "Omar Haddad", "Omar Haddad's order with the ruby ring arrived.", "order-2008"],
  [ORDER, "Ruby Patel", "My order, the blender, is here.", "order-2009", "ruby-patel"],
  [ORDER, "Omar Haddad", "The kettle in my order leaks.", "order-2007", "omar-haddad"],
  [ORDER, "Ruby Patel", "Ruby Patel's order that Lena Shah looks after is lost.", "order-2010"],
  [ORDER, "Omar Haddad", "Tom Vega sent off Omar Haddad's order.", "order-2007"],
  [C, "Lee", "Tom Vega spoke to Lee about the order.", "ann-lee"],
  [C, "Chen", "Lena Shah handles the order Chen placed.", "michael-chen"],
  // What is named has nothing to do with it, or does not settle it.
  [C, "M. Chen", "M. Chen phoned.", "?"],
  [C, "M. Chen", "Tom Becker took a call from M. Chen.", "?"],
  [C, "Chen", "Chen would like to buy a toaster like the one of David Rossi.", "?"],
  [C, "Rossi", "Lena Shah is out, so I called Rossi back.", "?"],
  [C, "A. Lee", "A. Lee asked if we sell a desk lamp.", "?"],
  [C, "Lee", "Lee is moving from Berlin to Hamburg.", "?"],
  [C, "Rossi", "Rossi asked for the price of a kettle.", "?"],
  [C, "Chen", "Chen's hold is lifted.", "?", "tom-becker"],
  [C, "Rossi", "Rossi phoned, please call back.", "?", "lena-shah"],
  [C, "A. Lee", "A. Lee is on hold now.", "?", "tom-vega"],
  [S, "Tom", "Tom is off sick.", "?"],
  [S, "Lena", "Lena is away, says Priya Nair.", "?", "priya-nair"],
  [S, "Tom", "Tom takes the kettle back to the store room.", "?"],
  [S, "Lena", "Lena is off to Lyon for the weekend.", "?"],
  [S, "Tom", "Both #2001 and #2003 go to Tom.", "?"],
  [S, "Lena", "Lena can have #2005 from Monday.", "?"],
  [ORDER, "Omar Haddad", "Omar Haddad's order arrived.", "?"],
  [ORDER, "Ruby Patel", "Is my order coming to Porto?", "?", "ruby-patel"],
  [ORDER, "Omar Haddad", "Omar Haddad's order arrived, says Priya Nair.", "?"],
  [ORDER, "Ruby Patel", "Where is my order? The toaster I had before was fine.", "?", "ruby-patel"],
  [C, "Chen", "Chen and Sofia Rossi are friends.", "?"],
  [C, "M. Chen", "M. Chen asked about #2001 and #2002.", "?"],
];

const TENANT = `links-${Date.now()}`;
const ref = (domain, range) => ({ domain, kind: "ref", range });
await call(TENANT, "defineOntology", {
  types: Object.keys(WORLD),
  entities: { order: { prefix: "order-" } },
  predicates: { lives_in: ref("customer", "city"), customer: ref("order", "customer"), owner: ref("order", "staff"), product: ref("order", "product") },
  paths: { their_order: { description: "An order of the customer.", from: "customer", steps: [{ predicate: "customer", back: true }] } },
});
const fact = (subject, predicate, value) => ({ op: "assert", subject, predicate, value, validFrom: T0 });
await call(TENANT, "transact", [
  ...Object.entries(WORLD).flatMap(([type, names]) => names.map((name) => ({ op: "entity", id: slug(name), type }))),
  ...Object.entries(CITY).map(([customer, city]) => fact(customer, "lives_in", city)),
  ...ORDERS.flatMap(([n, customer, owner, product]) => [
    { op: "entity", id: `order-${n}`, type: "order" },
    fact(`order-${n}`, "customer", customer), fact(`order-${n}`, "owner", owner), fact(`order-${n}`, "product", product),
  ]),
]);

// One link away it is chosen; two away it is only put first of the candidates.
const count = {};
for (const [kind, name, text, answer, sender] of CASES) {
  const [type, path] = [kind].flat();
  const { id, by, candidates } = await call(TENANT, "resolve", { type, name, path, text, ...(sender ? { near: [sender] } : {}) });
  const how = id !== null ? "chosen" : by.length > 0 ? "suggested" : "asks";
  const given = id ?? candidates[0];
  let as = `${answer === "?" ? "trap" : "settled"}: ${how}`;
  if (answer !== "?" && how !== "asks") as += given === answer ? ", right" : ", wrong";
  count[as] = (count[as] ?? 0) + 1;
  if (args.show) console.log(`${as} | ${text} [${name}] ${how === "asks" ? "" : `${given} by ${by.join(", ")}`}`);
}
console.log(count);
