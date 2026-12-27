# 0044: Telling a plugin that its receiver was retuned

Status: accepted

## Context

A plugin bound to a VFO gets that VFO's samples. The user can move the VFO at any time, and nothing
told the plugin: `freq_hz` of the hello stays the start value and `tuning_epoch` counted only the
retunes a plugin asked for itself. The TETRA plugin needs the frequency to know which channel
allocations are those of the timeslots it receives. Inferring it from the signal is not safe: the
access assignment is not error corrected.

## Decision

- The device daemon says on every `audio` and `iq` tap chunk where the VFO was
  (`Sh-Tuned-Hz` message header), so the information travels with the samples.
- The plugin host raises `tuning_epoch` when it changes.
- A framed plugin with the capability `tuned` gets `control` `{"cmd":"tuned","freq_hz":N}` before
  the first samples of a new frequency (and once at the start). The control API refuses that `cmd`.

The protocol version stays 1: nothing changes for a plugin that does not ask.

## Consequences

The TETRA plugin follows the receiver without a restart. A device daemon that does not send the
header gives the old behaviour. Plugins on the simple (stdin) transport are not told.
