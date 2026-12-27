// The one piece of Node the tests use, to read a stylesheet, a source or a
// fixture. Not `@types/node`: that puts Node's globals in the app's types too.
declare module "node:fs" {
  export function readFileSync(path: URL | string, encoding: "utf8"): string;
}
