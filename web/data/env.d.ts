interface ImportMeta {
  readonly env: { readonly VITE_XD_VERSION?: string };
}
declare module "*?worker&url" {
  const file: string;
  export default file;
}
declare module "*?raw" {
  const text: string;
  export default text;
}
