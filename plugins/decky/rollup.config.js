import deckyPlugin from "@decky/rollup";
import fs from "fs";
import path from "path";
import ts from "typescript";

const sharedRoot = path.resolve("../../packages/shared/src");
const base = deckyPlugin({});

export default {
  ...base,
  plugins: [
    {
      name: "workspace-shared-ts",
      resolveId(source, importer) {
        if (source.includes("packages/shared/src/")) {
          const file = source.split("packages/shared/src/")[1];
          for (const ext of ["", ".tsx", ".ts"]) {
            const candidate = path.join(sharedRoot, `${file}${ext}`);
            try {
              if (fs.statSync(candidate).isFile()) return candidate;
            } catch {}
          }
        }
        if (importer && importer.startsWith(sharedRoot) && source.startsWith("./")) {
          for (const ext of ["", ".tsx", ".ts"]) {
            const candidate = path.resolve(path.dirname(importer), `${source}${ext}`);
            try {
              if (fs.statSync(candidate).isFile()) return candidate;
            } catch {}
          }
        }
        return null;
      },
      transform(code, id) {
        if (id.startsWith(sharedRoot) && (id.endsWith(".ts") || id.endsWith(".tsx"))) {
          const out = ts.transpileModule(code, {
            compilerOptions: {
              module: ts.ModuleKind.ESNext,
              target: ts.ScriptTarget.ES2020,
              jsx: ts.JsxEmit.ReactJSX,
            },
          });
          return { code: out.outputText, map: null };
        }
        return null;
      },
    },
    ...base.plugins,
  ],
};
