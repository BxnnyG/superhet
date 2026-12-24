# ADR-0041: TETRA direct mode: an own receiver next to tetra-rx in the TETRA plugin

**Status:** accepted (2026-12-24)

## Context

ADR-0004 asks for TMO and DMO reception. The TMO half is the interim plugin of ADR-0021, which leaves
everything above the bits to `tetra-rx` of osmo-tetra. osmo-tetra has no direct mode, and no
maintained open-source DMO decoder is known. The owner's main direct mode equipment is a radio used
as DMO repeater or gateway.

Direct mode differs from the TMO downlink where it matters for a receiver: the carrier exists only
while somebody transmits, synchronisation comes from the synchronisation burst (DSB), there is no
cell, and traffic is scrambled with a colour code derived from addresses in that burst.

## Decision

- **A Rust receiver for direct mode inside the existing plugin** (`tetra/dmo/`: burst detection,
  lower MAC, PDUs, call state; pure modules without I/O). The speech goes to the user's ETSI codec in
  the block format `tetra-rx` uses for TMO, so codec handling is unchanged. No codec and no
  encryption code is added.
- **Not yet the `superhet-tetra` stack of ADR-0004.** The modules are written so that they can move
  into such a crate; TMO stays with `tetra-rx` for now.
- **Burst-wise demodulation** instead of the streaming demodulator of the TMO path: training
  sequences are found by correlating phase steps, which also yields carrier offset and timing, so
  nothing has to settle before the first burst.
- **Config `mode`: `auto` (default), `tmo`, `dmo`.** In `auto` both receive the same samples. The TMO
  path is unchanged; the direct mode search is a few correlations per sample. `tetra-rx` mistakes a
  direct mode synchronisation burst for a cell's (same training sequence and coding), so for 10 s
  after a decoded DSB its reports are ignored. A TMO burst never passes as a DSB (system code). `dmo`
  and a missing `tetra-rx` do not start it.
- **Same event names** `tetra.call.start` / `.end`, `tetra.sds`, `tetra.status`, with `mode: "dmo"`,
  `via` (direct, repeater, gateway) and the repeater or gateway address. No new events, no migration.
- **A DMO call is a conversation**, not one transmission: changeovers within the reservation stay in
  one call; release, end of reservation or silence end it.
- **Testing** against a transmitter written from the standard, kept separate from the decoder, plus
  the shared coding against osmo-tetra's TMO burst.

## Consequences

- Direct mode works without `tetra-rx`; signalling needs nothing installed, voice the user's codec.
- Nothing was received on air and no recording of real equipment exists. Both the decoder and the test
  transmitter are readings of the same standard: a wrong reading passes the tests. The first run with
  real equipment is the actual verification (`docs/tetra-dmo-notes.md`, "Unclear or not covered").
- Half a slot of speech left by signalling in the other half is not played (60 ms gap), as in TMO.
- Encrypted transmissions are flagged and not interpreted; with class DM-2-C not even the parties.
- A single-frequency repeater is heard on both links; one is used. A two-frequency repeater or
  gateway needs a receiver on the frequency of interest.
- Data calls, packet data, SDS-TL reports and gateway registration are not reported.
