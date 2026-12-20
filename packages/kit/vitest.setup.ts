// jsdom has no canvas and prints a notice on every getContext call. Vega falls back to its text
// width estimate when getContext returns null, which is what this stub makes explicit.
HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
