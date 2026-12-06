import { defineConfig } from "vite";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const host = process.env.TAURI_DEV_HOST;

function compileElm(optimize) {
  const elmBin = resolve("node_modules/.bin/elm");
  const outFile = resolve("src/elm-compiled.js");
  const args = ["make", "src/Main.elm", `--output=${outFile}`];
  if (optimize) args.push("--optimize");
  execFileSync(elmBin, args, { stdio: "inherit" });
  const raw = readFileSync(outFile, "utf8");
  const wrapped = `const __elmScope = {};\n(function() {\n${raw}\n}).call(__elmScope);\nexport const Elm = __elmScope.Elm;\n`;
  writeFileSync(outFile, wrapped, "utf8");
}

function elmDevPlugin() {
  return {
    name: "relay-elm",
    buildStart() {
      compileElm(process.env.NODE_ENV === "production");
    },
    configureServer(server) {
      server.watcher.add(resolve("src"));
      server.watcher.on("change", (file) => {
        if (file.endsWith(".elm")) {
          try {
            compileElm(false);
            server.ws.send({ type: "full-reload" });
          } catch (err) {
            console.error("Elm compile error:", err?.message ?? err);
          }
        }
      });
    },
  };
}

export default defineConfig({
  plugins: [elmDevPlugin()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**", "**/elm-stuff/**"],
    },
  },
  build: {
    target: ["es2021", "chrome100", "safari15"],
    outDir: "dist",
    emptyOutDir: true,
  },
});
