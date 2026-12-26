// Does `extract` know which thing a message means? A small shop whose words
// have more than one meaning, and 180 messages written by hand with the right
// answers: `dev` to work on, `held` to be scored once.
//
// The shard calls the Claude API, with the key in .dev.vars, and costs money:
// some $0.05 for 90 messages. Start `npx wrangler dev --var ADMIN_TOKEN:eval`, then:
//   node eval/entities.mjs --set dev [--paths no] [--old yes] [--max 0.15] [--show 40]
// `--paths no` leaves the paths out; `--old yes` is for a server from before paths were there.

import { args, call } from "./lme.mjs";

const DAY = 86_400_000;
const T0 = Date.UTC(2026, 0, 5, 9);
const OLD = args.old === "yes";
const PATHS = args.paths !== "no" && !OLD;
const slug = (s) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-");

const WORLD = {
  customer: ["Maria Chen", "Michael Chen", "Jordan Reyes", "Georgia Pratt", "Ann Lee", "David Kowalski", "Sofia Rossi", "Paris Nguyen", "Chase Miller", "Ruby Patel", "Omar Haddad"],
  staff: ["Tom Becker", "Lena Fischer", "Yuki Tanaka", "Jordan Blake", "Priya Shah", "Carlos Vega"],
  country: ["Jordan", "Georgia", "Turkey", "Chad", "France"],
  product: ["Apple laptop", "Apple corer", "Kettle", "Toaster", "Ruby ring", "Desk lamp", "Headphones"],
};
const MANAGER = { "tom-becker": "priya-shah", "lena-fischer": "priya-shah", "yuki-tanaka": "carlos-vega", "jordan-blake": "carlos-vega" };
// number, customer, owner, product, day placed, status
const ORDERS = [
  [1001, "maria-chen", "tom-becker", "kettle", 1, "arrived"],
  [1002, "maria-chen", "lena-fischer", "apple-laptop", 5, "shipped"],
  [1003, "michael-chen", "yuki-tanaka", "toaster", 2, "shipped"],
  [1004, "jordan-reyes", "jordan-blake", "headphones", 3, "shipped"],
  [1005, "georgia-pratt", "tom-becker", "ruby-ring", 2, "shipped"],
  [1006, "ann-lee", "lena-fischer", "desk-lamp", 4, "shipped"],
  [1007, "ann-lee", "yuki-tanaka", "kettle", 4, "shipped"],
  [1008, "david-kowalski", "tom-becker", "apple-corer", 3, "shipped"],
  [1009, "sofia-rossi", "jordan-blake", "toaster", 3, "arrived"],
  [1010, "paris-nguyen", "yuki-tanaka", "apple-laptop", 5, "shipped"],
  [1011, "chase-miller", "lena-fischer", "desk-lamp", 5, "shipped"],
  [1012, "ruby-patel", "tom-becker", "headphones", 4, "shipped"],
  [1013, "omar-haddad", "jordan-blake", "kettle", 4, "shipped"],
];

const ref = (type) => ({ kind: "ref", type, ...(OLD && type === "order" ? { prefix: "order-" } : {}) });
const one = (name, type, description, predicate, value) => ({
  description, fields: { [name]: ref(type) }, about: name, facts: [{ subject: `$${name}`, predicate, value }],
});
const orders = { predicate: "customer", back: true };
const open = { ...orders, where: [{ predicate: "status", op: "eq", value: "shipped" }] };
const ONTOLOGY = {
  types: Object.keys(WORLD).concat("order"),
  predicates: {
    on_hold: { domain: "customer", kind: "boolean" }, phoned: { domain: "customer", kind: "boolean" },
    customer: { domain: "order", kind: "ref", range: "customer" }, owner: { domain: "order", kind: "ref", range: "staff" },
    product: { domain: "order", kind: "ref", range: "product" }, status: { domain: "order", kind: "string" },
    refund_by: { domain: "order", kind: "ref", range: "staff" }, manager: { domain: "staff", kind: "ref", range: "staff" },
    away: { domain: "staff", kind: "boolean" }, faulty: { domain: "product", kind: "boolean" }, shipped_to: { domain: "country", kind: "boolean" },
  },
  events: {
    hold_placed: one("customer", "customer", "The account of a customer is put on hold: blocked, or to be blocked by word of the desk. Not when they wait on the phone.", "on_hold", true),
    hold_lifted: one("customer", "customer", "The hold on the account of a customer is lifted.", "on_hold", false),
    customer_phoned: one("customer", "customer", "A customer phoned us.", "phoned", true),
    order_arrived: one("order", "order", "An order arrived at its customer.", "status", "arrived"),
    order_cancelled: one("order", "order", "An order was cancelled.", "status", "cancelled"),
    order_assigned: {
      description: "A member of staff looks after an order from now on.", fields: { order: ref("order"), staff: ref("staff") }, about: "order",
      facts: [{ subject: "$order", predicate: "owner", value: "$staff" }],
    },
    refund_approved: {
      description: "A member of staff approved the refund of an order.", fields: { order: ref("order"), staff: ref("staff") }, about: "order",
      facts: [{ subject: "$order", predicate: "refund_by", value: "$staff" }],
    },
    staff_away: one("staff", "staff", "A member of staff is away from work.", "away", true),
    fault_reported: one("product", "product", "A product someone bought is broken or does not work.", "faulty", true),
    shipping_started: one("country", "country", "We begin to ship to a country.", "shipped_to", true),
    shipping_stopped: one("country", "country", "We no longer ship to a country.", "shipped_to", false),
  },
  ...(OLD ? {} : {
    entities: {
      customer: { description: "A person who buys from us. Not one of the staff, nor someone a customer speaks of, as a husband or a neighbour." },
      staff: { description: "A person who works for us: support, or a manager." },
      order: { description: "What a customer bought from us at one time, with a number. Not an instruction someone gives.", prefix: "order-" },
      product: { description: "A thing we sell, by its name in the shop. Not food, nor a thing bought elsewhere." },
      country: { description: "A country we may ship to. Not a person of that name." },
    },
  }),
  ...(PATHS ? {
    paths: {
      last_order: { description: "The order the customer placed last.", from: "customer", steps: [{ ...orders, latest: true }] },
      open_order: { description: "The order the customer waits for, or just got; also plainly \"their order\".", from: "customer", steps: [open] },
      order_customer: { description: "The customer whose order it is.", from: "order", steps: [{ predicate: "customer" }] },
      order_handler: { description: "Who looks after the order.", from: "order", steps: [{ predicate: "owner" }] },
      order_product: { description: "What was bought with the order.", from: "order", steps: [{ predicate: "product" }] },
      manager: { description: "The manager of a member of staff.", from: "staff", steps: [{ predicate: "manager" }] },
      last_order_product: { description: "What the customer bought last.", from: "customer", steps: [{ ...orders, latest: true }, { predicate: "product" }] },
      customer_handler: { description: "Who looks after the order the customer waits for.", from: "customer", steps: [open, { predicate: "owner" }] },
      order_handler_manager: { description: "The manager of whoever looks after the order.", from: "order", steps: [{ predicate: "owner" }, { predicate: "manager" }] },
      customer_handler_manager: { description: "The manager of whoever looks after the order the customer waits for.", from: "customer", steps: [open, { predicate: "owner" }, { predicate: "manager" }] },
    },
  } : {}),
};

// "Who> what"; without a name, the desk writes. Of several messages the last
// is the one asked about, and those before it are told only for what they say.
// The answer: events with the things they are of; "?" if which one cannot be
// told; "" if there is no event.
const SETS = {
  dev: {
    "one word, two meanings": [
      ["Jordan phoned about the refund, wants to know when it lands on the card.", "customer_phoned jordan-reyes"],
      ["From Monday we ship to Jordan.", "shipping_started jordan"],
      ["Jordan is off sick today, someone cover support please.", "staff_away jordan-blake"],
      ["Georgia is no longer on our shipping list, customs trouble.", "shipping_stopped georgia"],
      ["Block Georgia's account until the payment clears.", "hold_placed georgia-pratt"],
      ["Maria Chen has been on hold for ten minutes, can someone pick up line 2?", ""],
      ["The manager gave the order to clean the stock room.", ""],
      ["The Apple laptop from the returns desk won't switch on.", "fault_reported apple-laptop"],
      ["The apple in my lunch box was rotten.", ""],
      ["Turkey sandwiches for lunch, who wants one?", ""],
      ["We now deliver to Turkey too.", "shipping_started turkey"],
      ["Ruby rang this morning about her parcel.", "customer_phoned ruby-patel"],
      ["The ruby ring came back with a broken clasp.", "fault_reported ruby-ring"],
      ["Chase the courier about the late parcels.", ""],
      ["Put Chase Miller's account on hold.", "hold_placed chase-miller"],
      ["Paris called, she wants the invoice again.", "customer_phoned paris-nguyen"],
      ["Our Paris office has a new carpet.", ""],
      ["Chad is off our list, we stopped sending parcels there.", "shipping_stopped chad"],
    ],
    "short names": [
      ["M. Chen's account is on hold from now.", "?hold_placed"],
      ["Sofia rang about the toaster.", "customer_phoned sofia-rossi"],
      ["Mr Chen phoned.", "?customer_phoned"],
      ["Kowalski's account: hold is off again.", "hold_lifted david-kowalski"],
      ["Order 1003 goes to Lena.", "order_assigned order-1003 lena-fischer"],
      ["Omar H. phoned.", "customer_phoned omar-haddad"],
      ["A Mrs Lee phoned about two orders.", "customer_phoned ann-lee"],
    ],
    "who wrote it": [
      ["David Kowalski> The thing I bought, the apple corer, snapped in half.", "fault_reported apple-corer"],
      ["Yuki Tanaka> I'll take over #1005.", "order_assigned order-1005 yuki-tanaka"],
      ["Priya Shah> I've approved the refund for #1008.", "refund_approved order-1008 priya-shah"],
      ["Tom Becker> I'm out of office until Thursday.", "staff_away tom-becker"],
      ["Chase Miller> Order #1011 is here, thanks!", "order_arrived order-1011"],
      ["Lena Fischer> #1012 is mine now.", "order_assigned order-1012 lena-fischer"],
      ["Carlos Vega> Refund on 1003: fine by me, go ahead.", "refund_approved order-1003 carlos-vega"],
      ["Ruby Patel> I'm on holiday next week, please don't deliver then.", ""],
    ],
    "he, she, it": [
      [["Sofia Rossi phoned about her toaster.", "Put her account on hold, the card was stolen."], "hold_placed sofia-rossi"],
      [["#1010 left Hamburg yesterday.", "It has arrived."], "order_arrived order-1010"],
      [["Michael Chen is angry about the wait.", "I lifted the hold on his account."], "hold_lifted michael-chen"],
      [["Can Yuki handle #1008?", "Yes, it's Yuki's from today."], "order_assigned order-1008 yuki-tanaka"],
      [["Omar Haddad and David Kowalski both complained.", "Put his account on hold."], "?hold_placed"],
      [["We had a call from France about a job.", "They hung up."], ""],
      [["#1004 and #1012 are both late.", "It arrived just now."], "?order_arrived"],
    ],
    "others spoken of": [
      ["Maria Chen> My husband Karl phoned your competitor yesterday.", ""],
      ["Ann Lee> My neighbour Sofia says your shop is great.", ""],
      ["David Kowalski> My son Tom is away at camp.", ""],
      ["Georgia Pratt> My old kettle from another shop broke, so I'm looking for one.", ""],
      ["Ruby Patel> Please give the parcel to my sister Maria if I'm out.", ""],
    ],
    "two at once": [
      ["#1011 moves from Lena to Tom.", "order_assigned order-1011 tom-becker"],
      ["Priya approved the refund on #1012, Tom had asked for it.", "refund_approved order-1012 priya-shah"],
      ["Jordan Reyes phoned, and Jordan Blake is away, so I took the call.", "customer_phoned jordan-reyes; staff_away jordan-blake"],
      ["Hold on Ruby Patel's account, but take it off for Chase Miller.", "hold_placed ruby-patel; hold_lifted chase-miller"],
      ["We start shipping to Chad and stop shipping to France.", "shipping_started chad; shipping_stopped france"],
      ["Tom told Lena that Yuki has #1006 now.", "order_assigned order-1006 yuki-tanaka"],
    ],
    "slips of the pen": [
      ["Mariah Chen's account goes on hold.", "hold_placed maria-chen"],
      ["Davd Kowalski phoned.", "customer_phoned david-kowalski"],
      ["#1005 is for Lenna now.", "order_assigned order-1005 lena-fischer"],
      ["Sofia Rosi rang us.", "customer_phoned sofia-rossi"],
      ["Micheal Chen phoned.", "customer_phoned michael-chen"],
    ],
    "nobody, or not said who": [
      ["Please put the account on hold.", "?hold_placed"],
      ["The customer phoned again.", "?customer_phoned"],
      ["An order arrived this morning, forgot to note which.", "?order_arrived"],
      ["Someone from support is away today.", "?staff_away"],
      ["Something we sold is broken, no details yet.", "?fault_reported"],
      ["Good morning everyone!", ""],
      ["Could we ship to Turkey one day?", ""],
      ["Should we put Ann Lee on hold?", ""],
    ],
    "1 hop": [
      ["Michael Chen> My order arrived.", "order_arrived order-1003"],
      ["Ann Lee> My order arrived.", "?order_arrived"],
      ["Maria Chen> Please note that my last order has arrived.", "order_arrived order-1002"],
      ["Cancelled: the order of Paris Nguyen.", "order_cancelled order-1010"],
      ["Whoever bought with order #1013 just phoned.", "customer_phoned omar-haddad"],
      ["The person looking after #1010 is away today.", "staff_away yuki-tanaka"],
      ["Lena's manager is away this week.", "staff_away priya-shah"],
      ["What came with #1005 is broken.", "fault_reported ruby-ring"],
      ["Block the account of the customer of #1008.", "hold_placed david-kowalski"],
      ["David Kowalski> You can close it, my order came today.", "order_arrived order-1008"],
      ["Chase Miller's order was cancelled by phone, he changed his mind.", "order_cancelled order-1011"],
      ["Refund for #1012 approved by Tom's manager.", "refund_approved order-1012 priya-shah"],
    ],
    "2 hops": [
      ["Ruby Patel> The thing I got from you last is broken.", "fault_reported headphones"],
      ["Whoever handles Georgia Pratt's order is away.", "staff_away tom-becker"],
      ["The manager of whoever looks after #1004 approved the refund.", "refund_approved order-1004 carlos-vega"],
      ["Maria Chen> What I bought last does not work.", "fault_reported apple-laptop"],
      ["#1003 goes to whoever has the order of Chase Miller.", "order_assigned order-1003 lena-fischer"],
      ["The colleague who looks after Michael Chen's order is off sick.", "staff_away yuki-tanaka"],
      ["Whoever looks after Ann Lee's order is away.", "?staff_away"],
      ["#1005: refund approved by the handler's manager.", "refund_approved order-1005 priya-shah"],
      ["Omar Haddad> The item from my last purchase came broken.", "fault_reported kettle"],
    ],
    "3 hops": [
      ["The manager of whoever looks after Paris Nguyen's order is away.", "staff_away carlos-vega"],
      ["The boss of the person handling Ruby Patel's order is on leave.", "staff_away priya-shah"],
      ["Refund for #1010 approved by the manager of whoever handles Chase Miller's order.", "refund_approved order-1010 priya-shah"],
      ["The manager above whoever has David Kowalski's order is off this week.", "staff_away priya-shah"],
      ["The manager of the colleague on Jordan Reyes's order is out today.", "staff_away carlos-vega"],
    ],
  },
  held: {
    "one word, two meanings": [
      ["Georgia phoned, she can't log in.", "customer_phoned georgia-pratt"],
      ["Good news: Georgia is open for our parcels as of today.", "shipping_started georgia"],
      ["We have stopped shipments to Jordan.", "shipping_stopped jordan"],
      ["Jordan's account is blocked from today, too many chargebacks.", "hold_placed jordan-reyes"],
      ["Jordan is on leave, please hand his tickets round the support team.", "staff_away jordan-blake"],
      ["Hold on a second, I'm on the other line with Sofia Rossi.", ""],
      ["In order to finish early, we skip the meeting.", ""],
      ["Keep the storage shelves in order, please.", ""],
      ["A customer's Apple corer lost its blade on first use.", "fault_reported apple-corer"],
      ["The apples from the canteen are bad again.", ""],
      ["The turkey in the canteen was dry.", ""],
      ["Shipping to Turkey ends today.", "shipping_stopped turkey"],
      ["Chase phoned, he moved house.", "customer_phoned chase-miller"],
      ["Please chase up the supplier.", ""],
      ["Ruby's hold is lifted, all paid.", "hold_lifted ruby-patel"],
      ["She wore a ruby dress to the party.", ""],
      ["Chad can order from us now, we ship there from today.", "shipping_started chad"],
      ["Tom flies to Paris for fun, lucky him.", ""],
    ],
    "short names": [
      ["J. Reyes phoned.", "customer_phoned jordan-reyes"],
      ["Chen's account is blocked now.", "?hold_placed"],
      ["Miss Patel rang about the headphones.", "customer_phoned ruby-patel"],
      ["Order 1006 belongs to Priya from now on.", "order_assigned order-1006 priya-shah"],
      ["Took the hold off Rossi's account.", "hold_lifted sofia-rossi"],
      ["Ms Nguyen phoned.", "customer_phoned paris-nguyen"],
      ["M Chen called us twice today.", "?customer_phoned"],
    ],
    "who wrote it": [
      ["Lena Fischer> I am looking after #1004 from here on.", "order_assigned order-1004 lena-fischer"],
      ["Carlos Vega> #1013: I approve the refund.", "refund_approved order-1013 carlos-vega"],
      ["Yuki Tanaka> Not at work today, fever.", "staff_away yuki-tanaka"],
      ["Paris Nguyen> 1010 got here this morning.", "order_arrived order-1010"],
      ["Jordan Blake> Give me #1001, I'll see to it from now on.", "order_assigned order-1001 jordan-blake"],
      ["Michael Chen> The toaster you sold me sparks and dies.", "fault_reported toaster"],
      ["Sofia Rossi> I'm away until Friday.", ""],
      ["Priya Shah> Yes to the refund on 1006.", "refund_approved order-1006 priya-shah"],
    ],
    "he, she, it": [
      [["Paris Nguyen says her card was cloned.", "Her account is on hold as of now."], "hold_placed paris-nguyen"],
      [["#1012 was due on Monday.", "It got there today."], "order_arrived order-1012"],
      [["Georgia Pratt paid the open bill.", "So the hold on her is lifted."], "hold_lifted georgia-pratt"],
      [["Who can take #1007?", "Tom does, from today."], "order_assigned order-1007 tom-becker"],
      [["Maria Chen and Ann Lee were both in the queue.", "She phoned again just now."], "?customer_phoned"],
      [["#1005 and #1006 were in the same van.", "It was cancelled this morning."], "?order_cancelled"],
      [["Is Lena at work?", "No, she is away all week."], "staff_away lena-fischer"],
    ],
    "others spoken of": [
      ["Chase Miller> My wife Ruby loves the lamp.", ""],
      ["Omar Haddad> My brother David phoned his bank about this.", ""],
      ["Paris Nguyen> My colleague Lena is away, so I collect her post.", ""],
      ["Michael Chen> The kettle at my mother's place is broken, it's twenty years old.", ""],
      ["Sofia Rossi> My order from another shop arrived, yours is still better.", ""],
    ],
    "two at once": [
      ["#1003 goes from Yuki to Jordan Blake.", "order_assigned order-1003 jordan-blake"],
      ["Carlos approved the refund for #1004 after Jordan Reyes complained.", "refund_approved order-1004 carlos-vega"],
      ["#1008 arrived, #1010 is cancelled.", "order_arrived order-1008; order_cancelled order-1010"],
      ["Omar Haddad phoned and Michael Chen's account is now on hold.", "customer_phoned omar-haddad; hold_placed michael-chen"],
      ["France is back on the shipping list, Georgia is off it.", "shipping_started france; shipping_stopped georgia"],
      ["Lena asked Priya, and Priya approved the refund for #1011.", "refund_approved order-1011 priya-shah"],
    ],
    "slips of the pen": [
      ["Georgia Prat phoned.", "customer_phoned georgia-pratt"],
      ["Hold on the account of Omar Hadad, starting now.", "hold_placed omar-haddad"],
      ["Order #1009 is with Yukki from today.", "order_assigned order-1009 yuki-tanaka"],
      ["Chase Milller's hold is lifted.", "hold_lifted chase-miller"],
      ["Paris Nguyn phoned us.", "customer_phoned paris-nguyen"],
    ],
    "nobody, or not said who": [
      ["Block that account right away, it's done on my word.", "?hold_placed"],
      ["Got a call from a customer, no name.", "?customer_phoned"],
      ["One of the orders was cancelled, check the list.", "?order_cancelled"],
      ["One of our staff is away sick.", "?staff_away"],
      ["We ship to one more country as of today, I'll tell you which later.", "?shipping_started"],
      ["Thanks, have a nice evening.", ""],
      ["Can somebody take #1003?", ""],
      ["Maybe we should cancel #1007.", ""],
    ],
    "1 hop": [
      ["Georgia Pratt> My order is here, thank you.", "order_arrived order-1005"],
      ["Ann Lee> Cancelled my order on the phone with you, just to confirm.", "?order_cancelled"],
      ["Ruby Patel's order arrived.", "order_arrived order-1012"],
      ["The customer of order #1005 phoned.", "customer_phoned georgia-pratt"],
      ["Whoever has #1008 is off today.", "staff_away tom-becker"],
      ["Yuki's boss is on holiday.", "staff_away carlos-vega"],
      ["The thing sold with #1011 is defective.", "fault_reported desk-lamp"],
      ["Lift the hold for the buyer of #1010, done.", "hold_lifted paris-nguyen"],
      ["Omar Haddad> My order was delivered an hour ago.", "order_arrived order-1013"],
      ["The order of David Kowalski is cancelled.", "order_cancelled order-1008"],
      ["Maria Chen> The latest order I placed got here.", "order_arrived order-1002"],
      ["#1010's refund was approved by Yuki's manager.", "refund_approved order-1010 carlos-vega"],
    ],
    "2 hops": [
      ["Paris Nguyen> What I ordered last is dead on arrival.", "fault_reported apple-laptop"],
      ["The colleague handling Omar Haddad's order is away today.", "staff_away jordan-blake"],
      ["The boss of whoever handles #1006 approved the refund.", "refund_approved order-1006 priya-shah"],
      ["Chase Miller> The last thing I bought from you flickers and goes out.", "fault_reported desk-lamp"],
      ["#1012 goes to whoever looks after Jordan Reyes's order.", "order_assigned order-1012 jordan-blake"],
      ["Whoever is on Ruby Patel's order is home sick.", "staff_away tom-becker"],
      ["The person looking after the order of Ann Lee is on leave.", "?staff_away"],
      ["Refund on #1003 approved by the manager of its handler.", "refund_approved order-1003 carlos-vega"],
      ["The last thing Georgia Pratt bought is broken, she sent a photo.", "fault_reported ruby-ring"],
    ],
    "3 hops": [
      ["The manager of whoever handles Omar Haddad's order is away.", "staff_away carlos-vega"],
      ["The boss of the colleague looking after Georgia Pratt's order is sick at home.", "staff_away priya-shah"],
      ["Refund for #1003 approved by the manager of whoever looks after Paris Nguyen's order.", "refund_approved order-1003 carlos-vega"],
      ["The manager over the person on Chase Miller's order is on leave.", "staff_away priya-shah"],
      ["The manager of whoever has Michael Chen's order is out this week.", "staff_away carlos-vega"],
    ],
  },
};

const TENANT = `entities-${Date.now()}`;
await call(TENANT, "defineOntology", ONTOLOGY);
await call(TENANT, "transact", [
  ...Object.entries(WORLD).flatMap(([type, names]) => names.map((name) => ({ op: "entity", id: slug(name), type }))),
  ...Object.entries(MANAGER).map(([subject, value]) => ({ op: "assert", subject, predicate: "manager", value, validFrom: T0 })),
  ...ORDERS.flatMap(([number, customer, owner, product, day, status]) => {
    const subject = `order-${number}`;
    const fact = (predicate, value) => ({ op: "assert", subject, predicate, value, validFrom: T0 + day * DAY });
    return [{ op: "entity", id: subject, type: "order" }, fact("customer", customer), fact("owner", owner), fact("product", product), fact("status", status)];
  }),
  { op: "entity", id: "reader", type: "staff" },
]);
await call(TENANT, "definePolicy", {
  id: "reads", action: "extract", effect: "allow",
  effects: Object.keys(ONTOLOGY.events).map((predicate) => ({ op: "claim", subject: "*", predicate })),
});

const people = new Set([...WORLD.customer, ...WORLD.staff]);
const cases = Object.entries(SETS[args.set ?? "dev"]).flatMap(([kind, list]) => list.map(([said, answer]) => ({ kind, said: [said].flat(), answer })));
const MAX = Number(args.max ?? 0.15);
const tokens = { input: 0, output: 0 };
const cost = () => (tokens.input * 0.1 + tokens.output * 0.5) / 1e6;

async function ask(c, i) {
  const messages = c.said.map((line, n) => {
    const [, from = "Desk", text] = /^(?:([^>]+)> )?(.*)$/.exec(line);
    return { id: String(n), at: T0 + 20 * DAY + i * 3_600_000 + n * 60_000, from, text, ...(people.has(from) ? { sender: slug(from) } : {}) };
  });
  const read = await call(TENANT, "extract", { actor: "reader", messages });
  if (read.error !== null) throw new Error(read.error);
  tokens.input += read.tokens?.input ?? 0;
  tokens.output += read.tokens?.output ?? 0;
  if (cost() > MAX) throw new Error(`stopped at $${cost().toFixed(3)}`);
  c.read = read;
}
let next = 0;
await Promise.all(Array.from({ length: 6 }, async () => {
  while (next < cases.length) {
    const i = next++;
    await ask(cases[i], i);
  }
}));

// Of the last message only: what was claimed, against the answer.
const claims = new Map((await call(TENANT, "claims", { limit: 10000 })).map((c) => [c.id, c]));
const table = {};
const wrongs = [];
for (const c of cases) {
  const last = c.said.at(-1).replace(/^[^>]+> /, "");
  const said = c.read.claimIds.map((id) => claims.get(id)).filter((x) => x.evidence.endsWith(last))
    .map((x) => [x.predicate, ...Object.keys(ONTOLOGY.events[x.predicate].fields).map((f) => x.value[f])].join(" ")).sort();
  const unclear = (c.read.unclear ?? []).map((u) => `?${u.event}`);
  // Who is meant cannot be told: a person is to be asked of this event, and of no other.
  const doubts = c.answer.split("; ").filter((a) => a.startsWith("?"));
  const asks = new Set(unclear).size === new Set(doubts).size && doubts.every((d) => unclear.includes(d));
  const want = c.answer === "" ? [] : c.answer.split("; ").filter((a) => !a.startsWith("?")).sort();
  const row = (table[c.kind] ??= { messages: 0, right: 0, wrong: 0, "nothing said": 0, "asks a person": 0 });
  row.messages++;
  // A claim that should not be is a wrong one. Where it cannot be told, a person must be asked.
  const wrong = said.filter((x) => !want.includes(x));
  const same = String(said) === String(want);
  if (wrong.length > 0) row.wrong++;
  else if (same && asks) row.right++;
  else if (unclear.length > 0) row["asks a person"]++;
  else row["nothing said"]++;
  if (wrong.length > 0 || !same || !asks) {
    wrongs.push(`${c.kind} | ${c.said.join(" / ")}\n    wanted ${c.answer || "nothing"}; got ${[...said, ...unclear].join("; ") || "nothing"}${(c.read.unclear ?? []).map((u) => ` ${JSON.stringify(u.fields)}`).join("")}${c.read.refused.map((r) => ` refused: ${r.reason}`).join("")}`);
  }
}
const total = Object.values(table).reduce((sum, r) => Object.fromEntries(Object.entries(r).map(([k, v]) => [k, v + (sum[k] ?? 0)])), {});
console.table({ ...table, all: total });
console.log(`${args.set ?? "dev"}${OLD ? ", old" : PATHS ? "" : ", no paths"}: ${tokens.input} tokens in, ${tokens.output} out, $${cost().toFixed(4)}`);
if (args.show) console.log(wrongs.slice(0, Number(args.show)).join("\n"));
