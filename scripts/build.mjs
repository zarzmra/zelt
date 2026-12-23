// Bundles the vanilla TypeScript frontend into ./dist (one JS file, one CSS file).
import { build, context } from "esbuild";
import { copyFile, mkdir } from "node:fs/promises";

const watch = process.argv.includes("--watch");

const options = {
  entryPoints: ["src/main.ts"],
  outdir: "dist",
  bundle: true,
  format: "iife",
  target: "es2022",
  minify: !watch,
  sourcemap: watch ? "inline" : false,
  legalComments: "none",
  logLevel: "info",
};

async function copyStatic() {
  await mkdir("dist", { recursive: true });
  await copyFile("src/index.html", "dist/index.html");
}

if (watch) {
  const ctx = await context(options);
  await copyStatic();
  await ctx.watch();
} else {
  await build(options);
  await copyStatic();
}
