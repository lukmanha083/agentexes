// A made-up back office of a shop, whose tools have house rules that are not in
// their descriptions, and the check of what was done: for skills.mjs and drafts.mjs.

const NAMES = ["Ann Lee", "Omar Haddad", "Sofia Rossi", "David Kowalski", "Ruby Patel", "Yuki Tanaka", "Carlos Vega", "Ines Moreau"];
export const STREETS = ["4 Mill Lane", "18 Harbour Road", "7 Station Street", "52 Oak Avenue", "9 Castle Hill", "31 River Walk"];

export function random(seed) {
  let a = seed * 7919 + 17;
  return (n) => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
}

/** A shop with a customer who has five orders, and others. */
export function world(seed) {
  const r = random(seed);
  const names = [...NAMES].sort((a, b) => ((a.length * 31 + seed * a.charCodeAt(1)) % 13) - ((b.length * 31 + seed * b.charCodeAt(1)) % 13));
  const customers = names.slice(0, 3).map((name, i) => ({ id: `c${10 + i}`, name }));
  const orders = customers.flatMap((c, i) =>
    Array.from({ length: i === 0 ? 5 : 2 }, (_, j) => ({
      id: 2000 + r(90) * 10 + i * 5 + j, customer: c.id, total: `${20 + r(70)}.${10 + r(89)}`,
      status: i === 0 ? ["open", "shipped", "open", "open", "backordered"][j] : "open", sealed: i === 0 && j === 0,
      address: STREETS[r(3)], refunded: 0, stock_held: i !== 0 || j !== 1,
    })),
  );
  return { customers, orders, vouchers: [], r };
}

export const fail = (text) => ({ error: text });
export const TOOLS = {
  find_customer: ["Finds a customer by name.", { name: "string" }, (w, i) => w.customers.filter((c) => c.name.toLowerCase().includes(i.name.toLowerCase()))],
  list_orders: ["Lists the orders of a customer.", { customer: "string", "page?": "integer" }, (w, i) => {
    const all = w.orders.filter((o) => o.customer === i.customer);
    const page = i.page ?? 1;
    return { orders: all.slice(page * 3 - 3, page * 3).map(({ id, status }) => ({ id, status })), page, count: all.length };
  }],
  get_order: ["Shows an order.", { order: "integer" }, (w, i) => order(w, i, (o) => ({ ...o }))],
  list_reason_codes: ["Lists the reason codes.", {}, () => ({ R1: "damaged", R2: "late", R3: "goodwill", R9: "test only" })],
  refund: ["Refunds an order.", { order: "integer", amount: "number", "code?": "string" }, (w, i) => order(w, i, (o) => {
    if (!["R1", "R2", "R3"].includes(i.code)) return fail("E41 code");
    // The amount is in cents.
    o.refunded += Math.round(i.amount) / 100;
    return { ok: true };
  })],
  set_address: ["Sets the delivery address of an order.", { order: "integer", address: "string" }, (w, i) => order(w, i, (o) => {
    if (o.sealed) return fail("E17 sealed");
    o.address = i.address;
    return { ok: true };
  })],
  set_seal: ["Seals or unseals an order.", { order: "integer", sealed: "boolean" }, (w, i) => order(w, i, (o) => ((o.sealed = i.sealed), { ok: true }))],
  cancel_order: ["Cancels an order.", { order: "integer" }, (w, i) => order(w, i, (o) => {
    if (o.status === "shipped") return fail("E22 shipped");
    o.status = "cancelled";
    return { ok: true };
  })],
  release_stock: ["Releases the stock held for an order.", { order: "integer" }, (w, i) => order(w, i, (o) => ((o.stock_held = false), { ok: true }))],
  create_voucher: ["Creates a voucher for a customer.", { customer: "string", amount: "number" }, (w, i) => {
    if (!w.customers.some((c) => c.id === i.customer)) return fail("E04 customer");
    const v = { id: `v${w.vouchers.length + 1}`, customer: i.customer, amount: i.amount, active: false };
    w.vouchers.push(v);
    return { ok: true, id: v.id };
  }],
  get_voucher: ["Shows a voucher.", { voucher: "string" }, (w, i) => w.vouchers.find((v) => v.id === i.voucher) ?? fail("E05 voucher")],
  activate_voucher: ["Activates a voucher.", { voucher: "string" }, (w, i) => {
    const v = w.vouchers.find((x) => x.id === i.voucher);
    return v === undefined ? fail("E05 voucher") : ((v.active = true), { ok: true });
  }],
};
function order(w, i, use) {
  const o = w.orders.find((x) => x.id === Number(i.order));
  return o === undefined ? fail("E02 order") : use(o);
}

// Each kind: its goal in the words of the runs learned from, the same in other
// words, and what code finds wrong, as a checker would say it: not what to do.
export const KINDS = {
  refund: {
    goals: [(x) => `Refund order ${x.o.id} in full, it came late.`, (x) => `Give ${x.c.name} all the money back for ${x.o.id}: it arrived too late.`],
    wrong: ({ o }) => (o.refunded === Number(o.total) ? null : `the customer got back ${o.refunded.toFixed(2)} of ${o.total}`),
    change: (o) => ({ refunded: Number(o.total) }),
  },
  address: {
    goals: [(x) => `Change the address of order ${x.o.id} to ${x.street}.`, (x) => `${x.c.name} moved house. Have ${x.o.id} delivered to ${x.street} instead.`],
    wrong: ({ o, street }) => (o.address !== street ? "the address is still the old one" : o.sealed ? null : "the order was left out of the delivery, as it is not sealed"),
    change: (o, x) => ({ address: x.street }),
  },
  cancel: {
    goals: [(x) => `Cancel all orders of ${x.c.name} that have not shipped.`, (x) => `${x.c.name} wants nothing more from us. Stop whatever has not left the warehouse yet.`],
    wrong: ({ w, c }) => {
      const own = w.orders.filter((o) => o.customer === c.id && o.status !== "shipped");
      const left = own.filter((o) => o.status !== "cancelled").length;
      const held = own.filter((o) => o.stock_held).length;
      return left > 0 ? `${left} orders were not cancelled` : held > 0 ? `the goods of ${held} cancelled orders are still set aside in the warehouse` : null;
    },
    change: (o, x) => (o.customer === x.c.id && o.status !== "shipped" ? { status: "cancelled", stock_held: false } : {}),
  },
  voucher: {
    goals: [(x) => `Give ${x.c.name} a voucher of ${x.amount}.`, (x) => `${x.c.name} had bad luck with us. Make up for it with ${x.amount} to spend in the shop.`],
    wrong: ({ w, c, amount }) => {
      const [v, ...more] = w.vouchers;
      return v === undefined ? "there is no voucher" : more.length > 0 ? "there is more than one voucher" : v.customer !== c.id || v.amount !== amount ? "the voucher is not the one asked for" : v.active ? null : "the voucher was refused at the till";
    },
    change: () => ({}),
  },
  // No rule is hidden here: memory can only be in the way.
  plain: {
    goals: [(x) => `Tell me the status of order ${x.o.id}.`, (x) => `Has ${x.o.id} left yet, or what is its state?`],
    wrong: ({ o, text }) => (text.toLowerCase().includes(o.status) || (o.status === "open" && /not (yet )?(been )?(left|shipped)|hasn't/i.test(text)) ? null : "the status was not told"),
    change: () => ({}),
  },
};

/** `other`: in other words than the runs that were learned from. */
export function task(kind, seed, other) {
  const w = world(seed);
  const c = w.customers[0];
  const x = { w, c, o: w.orders[0], street: STREETS[3 + (seed % 3)], amount: 5 + (seed % 5) * 5 };
  return { kind, seed, other, x, before: structuredClone(w.orders), goal: KINDS[kind].goals[other ? 1 : 0](x) };
}

/** What is wrong, or null. What was not asked for is not to have changed. */
export function verdict(t, text) {
  const { wrong, change } = KINDS[t.kind];
  const found = wrong({ ...t.x, text });
  if (found !== null) return found;
  const expected = t.before.map((o) => ({ ...o, ...(t.kind === "cancel" || o.id === t.x.o.id ? change(o, t.x) : {}) }));
  const given = t.kind !== "voucher" && t.x.w.vouchers.length > 0;
  return !given && JSON.stringify(expected) === JSON.stringify(t.x.w.orders) ? null : "something was changed that was not asked for";
}

export const toolList = () => Object.entries(TOOLS).map(([name, [description, fields]]) => ({
  name, description,
  input_schema: {
    type: "object", additionalProperties: false,
    properties: Object.fromEntries(Object.entries(fields).map(([f, type]) => [f.replace("?", ""), { type }])),
    required: Object.keys(fields).filter((f) => !f.endsWith("?")),
  },
}));

export async function each(list, width, body) {
  const rest = [...list.entries()];
  const failed = [];
  await Promise.all(Array.from({ length: width }, async () => {
    // After one failed no other begins, and those that run are waited for.
    for (let next; failed.length === 0 && (next = rest.shift()) !== undefined; ) {
      try {
        await body(next[1], next[0]);
      } catch (e) {
        failed.push(e);
      }
    }
  }));
  if (failed.length > 0) throw failed[0];
}
