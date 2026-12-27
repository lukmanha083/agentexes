export function encode(value: unknown): Uint8Array;
export function decode(all: Uint8Array): any;
export function batch(t: number, dt: number, values: number[][], e?: number): Uint8Array;

export interface Response {
  v: number;
  req_hash: Uint8Array;
  now_ms: number;
  events_ack: number;
  up_ack?: number;
  down: unknown[];
  error?: [code: number, text: string];
}

export class Device {
  constructor(id: Uint8Array, keys: CryptoKeyPair, server: Uint8Array);
  static make(server: Uint8Array): Promise<Device>;
  id: Uint8Array;
  keys: CryptoKeyPair;
  kept: [seq: number, topic: string, payload: Uint8Array, flags: number][];
  registration(site: string, hint?: string): Promise<Record<string, string>>;
  publish(topic: string, payload: Uint8Array): void;
  document(): Record<string, unknown>;
  request(but?: { kid?: Uint8Array; type?: string; key?: CryptoKey; document?: unknown }): Promise<Uint8Array>;
  take(request: Uint8Array, response: Uint8Array): Promise<Response>;
}
