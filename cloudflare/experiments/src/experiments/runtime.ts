import { type Experiment, type Measured, type Step, whole } from "../experiment";
import built from "../runtime/built.json";
import isolate from "../runtime/isolate.wasm";

const steps: Record<string, Step> = {
  /** Does nothing: what a step costs without the runtime. */
  async nothing() {
    return {};
  },

  /** Makes `instances` instances of the runtime and runs each: it loads
   *  the library, activates a shard over a store in memory and has an
   *  actor reverse a list. With 0, the first failure, by its number. */
  async run(_state, params) {
    const instances = Number(params.instances);
    let failed = 0;
    let bytes = 0;
    for (let n = 0; n < instances; n += 1) {
      const instance = new WebAssembly.Instance(isolate, {});
      const ended = (instance.exports.main as (argc: number, argv: number) => number)(0, 0);
      if (failed === 0) failed = ended;
      bytes = (instance.exports.memory as WebAssembly.Memory).buffer.byteLength;
    }
    return { ended_with: failed, memory_bytes_of_an_instance: bytes };
  },
};

/** Fact 2: the runtime as a Worker loads it. How large it is, as it is
 *  and compressed (measured when it was built), that it runs in an
 *  isolate, and how long an instance takes to be made and run. */
export const runtime: Experiment = {
  fact: 2,
  about: "The runtime in Wasm: its size, and what it takes to make an instance and run it",
  steps,
  async drive(ask, params) {
    const instances = whole(params, "instances", 50, 500);
    const measured: Measured = {
      runtime_version: built.version,
      runtime_bytes: built.bytes,
      runtime_gzip_bytes: built.gzip_bytes,
      runtime_brotli_bytes: built.brotli_bytes,
      imports: WebAssembly.Module.imports(isolate).length,
      exports: WebAssembly.Module.exports(isolate)
        .map((given) => given.name)
        .join(", "),
    };
    // The first is the one that finds the module not yet compiled.
    let began = Date.now();
    Object.assign(measured, await ask("run", { instances: "1" }));
    measured.ms_for_the_first_instance = Date.now() - began;
    began = Date.now();
    await ask("nothing");
    const nothing = Date.now() - began;
    began = Date.now();
    const ran = await ask("run", { instances: String(instances) });
    measured.instances = instances;
    measured.ms_for_them = Date.now() - began - nothing;
    measured.all_ended_with = ran.ended_with ?? null;
    return measured;
  },
};
