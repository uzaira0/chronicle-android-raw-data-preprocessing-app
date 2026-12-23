import { describe, it, type TestFunction } from "vitest";

import { privateCorpusAvailable } from "./privateCorpus";

// These integrations parse the literature corpus and can run the generated
// Python validators. Under coverage individual cases have taken up to 21s.
// Keep other tests on Vitest's 5s default and honor explicit case deadlines.
const corpusTimeout = 45_000;
const corpusTest = it.skipIf(!privateCorpusAvailable);
const corpusSuite = describe.skipIf(!privateCorpusAvailable);

export function itWithPrivateCorpus(name: string, run: TestFunction, timeout = corpusTimeout) {
  corpusTest(name, run, timeout);
}

// Delegate tuple expansion, title formatting and skip handling to Vitest.
// Wrapping only registration preserves each()'s overloaded callback types.
itWithPrivateCorpus.each = new Proxy(corpusTest.each, {
  apply(each, _receiver, cases) {
    const register = Reflect.apply(each, corpusTest, cases) as ReturnType<typeof corpusTest.each>;
    return (name: string, run: TestFunction, timeout = corpusTimeout) => register(name, run, timeout);
  },
});

export function describeWithPrivateCorpus(name: string, run: () => void, timeout = corpusTimeout) {
  corpusSuite(name, { timeout }, run);
}
