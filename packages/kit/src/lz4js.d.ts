/** `lz4js` ships without types; the kit uses its frame codec for Power BI's compressed Arrow batches. */
declare module 'lz4js' {
  export function decompress(data: Uint8Array): Uint8Array;
  export function compress(data: Uint8Array): Uint8Array;
}
