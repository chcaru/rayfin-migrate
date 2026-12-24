`ipc.rs` generates invented Arrow IPC at test time; run the `rfm-fabric` and CLI tests
to regenerate the bodies. The basic `typed()` fixture has plain, uncompressed columns.
The compressed dictionary test uses separate Int8 dictionaries for Decimal(19,4) and
Date64, with a value and a blank in each column. Other tests configure schemas,
dictionary and record batches, and LZ4 frames to test individual rules. The writer
does not generate any service codes.

The other test bodies are the checked-in, base64-encoded Power BI replies in
`packages/kit/testdata/`: `refusal.arrow.b64`, `statements-refusal.arrow.b64`, and
`statements-two.arrow.b64`. The complete queries for `refusal` and `statements-two`
are in `packages/kit/src/answer.test.ts`; only the failing second statement of
`statements-refusal` was kept there. These replies contain recorded dictionary and LZ4 IPC.
