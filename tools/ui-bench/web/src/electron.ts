import { app, BrowserWindow } from "electron";
import { Effect, Match } from "effect";
import { createRequire } from "node:module";
import { join } from "node:path";
import { width, height, title } from "../../target/layout.json";

const start = Effect.gen(function* () {
  yield* Effect.tryPromise(() => app.whenReady());
  yield* Match.value(process.env.UI_BENCH_CAPTURE).pipe(
    Match.when(Match.string, () =>
      Effect.try(() => createRequire(__filename)(join(app.getAppPath(), "capture.node"))),
    ),
    Match.orElse(() => Effect.void),
  );
  const window = yield* Effect.try(
    () => new BrowserWindow({ width, height, title, frame: false, useContentSize: true }),
  );
  yield* Effect.tryPromise(() => window.loadFile(join(app.getAppPath(), "index.html")));
});

app.on("window-all-closed", () => app.quit());
Effect.runPromise(start);
