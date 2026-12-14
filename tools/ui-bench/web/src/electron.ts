import { app, BrowserWindow } from "electron";
import { Effect } from "effect";
import { join } from "node:path";
import { width, height, title } from "../../target/layout.json";

const start = Effect.gen(function* () {
  yield* Effect.tryPromise(() => app.whenReady());
  const window = yield* Effect.try(
    () => new BrowserWindow({ width, height, title, frame: false, useContentSize: true }),
  );
  yield* Effect.tryPromise(() => window.loadFile(join(app.getAppPath(), "index.html")));
});

app.on("window-all-closed", () => app.quit());
Effect.runPromise(start);
