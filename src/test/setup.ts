// jsdom has no ResizeObserver; the virtualizer needs one. It looks it up on
// `document.defaultView`, which may differ from `globalThis`: set both.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
for (const w of [globalThis, document.defaultView] as unknown as ({ ResizeObserver?: unknown } | null)[]) {
  if (w) w.ResizeObserver ??= ResizeObserverStub;
}
