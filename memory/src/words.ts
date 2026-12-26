// Finds values in texts, however they are written there: in other letters, with
// their marks apart, over a line break, as JSON or as JSON within JSON.

/** Where a text was cut short: see runs.ts. */
export const CUT = "characters left out]";
/** What is kept of what a claim rests on: see extract.ts. */
const EVIDENCE = 4000;
/** The least of a value that is known again where a text was cut. */
const LEAST = 8;
export const GONE = "[erased]";

/** A text in one way of writing, and of each letter of it where it stood. */
interface Folded {
  text: string;
  from: number[];
  to: number[];
}

function fold(raw: string): Folded {
  const letters: string[] = [];
  const from: number[] = [];
  const to: number[] = [];
  const put = (c: string, a: number, b: number) => {
    const last = letters.length - 1;
    if (/[\s\u0008]/.test(c)) {
      if (letters[last] === " ") to[last] = b;
      else letters.push(" "), from.push(a), to.push(b);
      return;
    }
    const low = c < "\u0080" ? c.toLowerCase() : c.normalize("NFD").toLowerCase().replace("i̇", "i").replace("ı", "i").replace("ς", "σ");
    // The point of an i that stands apart from it.
    if (low === "̇" && letters[last] === "i") to[last] = b;
    else for (const unit of low.split("")) letters.push(unit), from.push(a), to.push(b);
  };
  for (let i = 0; i < raw.length; ) {
    if (raw[i] !== "\\") {
      const c = String.fromCodePoint(raw.codePointAt(i)!);
      put(c, i, (i += c.length));
      continue;
    }
    let j = i;
    while (raw[j] === "\\") j++;
    const next = raw[j] ?? "";
    const code = next === "u" ? /^[\da-f]{4}/i.exec(raw.slice(j + 1, j + 5)) : null;
    if (code !== null) put(String.fromCharCode(parseInt(code[0], 16)), i, (j += 5));
    else if (next !== "" && "nrtfb".includes(next)) put(" ", i, ++j);
    else if (next === '"' || next === "/") put(next, i, ++j);
    else put("\\", i, j);
    i = j;
  }
  // Marks on one letter may be written in any order.
  for (const { 0: marks, index } of letters.join("").matchAll(/\p{M}{2,}/gu)) {
    const sorted = marks.normalize("NFD");
    if (sorted === marks) continue;
    const [a, b] = [from[index], to[index + marks.length - 1]];
    for (let i = 0; i < marks.length; i++) [letters[index + i], from[index + i], to[index + i]] = [sorted[i], a, b];
  }
  return { text: letters.join(""), from, to };
}

/** How much of the end of `a` is the start of `b`. */
function overlap(a: string, b: string): number {
  const text = `${b}\0${a.slice(-b.length)}`;
  const same = [0];
  for (let i = 1, k = 0; i < text.length; i++) {
    while (k > 0 && text[i] !== text[k]) k = same[k - 1];
    if (text[i] === text[k]) k++;
    same.push(k);
  }
  return same.at(-1)!;
}

const isWord = (c: string | undefined) => c !== undefined && /[\p{L}\p{M}\d]/u.test(c);
/** Of a script that sets no space between words. */
const isJoined = (c: string) => /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}]/u.test(c);

/** SQLite knows only the case of a to z, so it is asked for the longest part that is written in one way. */
function partsOf(value: string): string[] {
  const one = (c: string) => /[a-hj-z0-9]/.test(c) || (/\p{Lo}/u.test(c) && c.normalize("NFD") === c);
  const all = [...value.normalize("NFC").toLowerCase()].map((c) => (one(c) ? c : " ")).join("").split(" ");
  const part = all.sort((a, b) => b.length - a.length)[0].slice(0, 100);
  // Any letter may be written by its number.
  const parts = [part, "\\u00"];
  return /^[a-z0-9]*$/.test(part) ? parts : [...parts, `\\u${part.charCodeAt(part.search(/[^a-z0-9]/)).toString(16).padStart(4, "0")}`];
}

/** `whole`: not as a part of a longer word or number. */
export class Words {
  private values: { text: string; isNumber: boolean; parts: string[] }[];
  constructor(said: (string | number)[]) {
    this.values = said
      .map((v) => ({ text: fold(String(v)).text.replace(/^ | $|\\$/g, ""), isNumber: typeof v === "number", parts: partsOf(String(v)) }))
      .filter((v) => v.text !== "");
  }
  /** Parts of which each text that holds a value has one, in small letters. */
  get parts(): string[] {
    return [...new Set(this.values.flatMap((v) => v.parts))];
  }
  at(text: string): number {
    return this.places(text, false)[0]?.[0] ?? -1;
  }
  out(text: string, whole = false): string {
    let [out, after] = ["", 0];
    for (const [a, b] of this.places(text, whole)) {
      out += text.slice(after, a) + GONE;
      after = b;
    }
    return after === 0 ? text : out + text.slice(after);
  }
  is(n: number): boolean {
    return this.values.some((v) => v.text === String(n));
  }

  /** From where to where the values stand, in order; those that meet are one. */
  private places(raw: string, whole: boolean): [number, number][] {
    const { text, from, to } = fold(raw);
    const found: [number, number][] = [];
    for (const { text: value, isNumber } of this.values) {
      for (let a = text.indexOf(value); a >= 0; ) {
        const b = a + value.length;
        const good = this.stands(text, a, b, isNumber, whole) && from[a] !== from[a - 1] && from[b] !== from[b - 1];
        if (good) found.push([from[a], to[b - 1]]);
        a = text.indexOf(value, good ? b : a + 1);
      }
    }
    // The start of a value before a cut, and the end of one after it.
    const cuts = raw.includes(CUT) ? [...text.matchAll(/ ?\[\d+ characters left out\] ?/g)].map((m) => [m.index, m.index + m[0].length]) : [];
    if (raw.length === EVIDENCE) cuts.push([text.length, text.length]);
    for (const [a, b] of cuts) {
      // A letter of JSON may be cut in two.
      const end = text[a - 1] === "\\" ? a - 1 : a;
      for (const { text: value } of this.values) {
        const first = overlap(text.slice(Math.max(0, end - value.length), end), value);
        const last = overlap(value, text.slice(b, b + value.length));
        if (first >= LEAST) found.push([from[end - first], to[a - 1]]);
        if (last >= LEAST) found.push([from[b], to[b + last - 1]]);
      }
    }
    const one: [number, number][] = [];
    for (const [a, b] of found.sort((x, y) => x[0] - y[0])) {
      const last = one.at(-1);
      if (last !== undefined && a <= last[1]) last[1] = Math.max(last[1], b);
      else one.push([a, b]);
    }
    return one;
  }

  private stands(text: string, a: number, b: number, isNumber: boolean, whole: boolean): boolean {
    const [before, after] = [text[a - 1], text[b]];
    if (/\p{M}/u.test(after ?? "")) return false;
    if (isNumber) {
      // "12,5" may be one number or two: where only a person can tell, they are shown it.
      const point = whole ? /[.,]/ : /\./;
      const digit = (c: string | undefined) => /\d/.test(c ?? "");
      if (isWord(before) || isWord(after)) return false;
      if ((digit(text[a - 2]) && point.test(before)) || (digit(text[b + 1]) && point.test(after))) return false;
      return !whole || before !== "-";
    }
    const isApart = (outer: string | undefined, inner: string) => !isWord(outer) || !isWord(inner) || isJoined(inner);
    return !whole || (isApart(before, text[a]) && isApart(after, text[b - 1]));
  }
}
