# TETRA direct mode: constants and field layouts used by the decoder

What `crates/superhet-plugin-adapters/src/tetra/dmo/` relies on, with the clause of the standard, so
that it can be checked line by line. Numbers are facts from EN 300 396-2 (radio, "-2"), -3 (protocol,
"-3"), -4 (repeater), -5 (gateway) and EN 300 392-2 ("392-2"); no text of the standards is copied.
Decision record: ADR-0041. Open questions are collected at the end.

## Physical layer

| Item | Value | Clause |
|---|---|---|
| Modulation | pi/4-DQPSK, 18 000 symbols/s, root raised cosine 0.35 | -2 5 |
| Bits to phase step | 00 +pi/4, 01 +3pi/4, 11 -3pi/4, 10 -pi/4 (first bit sent first) | -2 5.4 table 1 |
| Timeslot / frame / multiframe | 255 symbols (510 bits) / 4 slots / 18 frames; frame 18 signalling only | -2 9.3 |
| Samples | 144 kHz: 8 per symbol, 2040 per slot, 8160 per frame | |
| Symbol times in a slot | SN0 (phase reference) at 17 symbols, SNn at n + 17 | -2 9.4.2.4, table 14 |
| Burst length | 470 bits (235 symbols) for DSB and DNB | -2 9.4.3 |

### Burst fields (bit numbers from 1; the code counts from 0)

| Burst | Field | Bits | Clause |
|---|---|---|---|
| DSB | preamble P3, phase adjustment | 1-12, 13-14 | -2 table 16 |
| DSB | frequency correction (f1-f8 = 1, f9-f72 = 0, f73-f80 = 1) | 15-94 | -2 9.4.3.3.1 |
| DSB | block 1 (SCH/S) | 95-214 | -2 table 16 |
| DSB | synchronisation training sequence | 215-252 | -2 table 16 |
| DSB | block 2 (SCH/H), tail | 253-468, 469-470 | -2 table 16 |
| DNB | preamble, phase adjustment | 1-12, 13-14 | -2 table 15 |
| DNB | block 1 | 15-230 | -2 table 15 |
| DNB | normal training sequence | 231-252 | -2 table 15 |
| DNB | block 2, tail | 253-468, 469-470 | -2 table 15 |

| Sequence | Bits | Clause |
|---|---|---|
| P1 (DNB, sequence 1) | 001100100011 | -2 9.4.3.3.3 |
| P2 (DNB, sequence 2) | 100110101001 | -2 9.4.3.3.3 |
| P3 (DSB) | 000101000111 | -2 9.4.3.3.4 |
| normal training 1 (TCH, SCH/F) | 1101000011101001110100 | -2 9.4.3.3.3 |
| normal training 2 (stolen: STCH) | 0111101001000011011110 | -2 9.4.3.3.3 |
| synchronisation training | 11000001100111001110100111000001100111 | -2 9.4.3.3.4 |

The phase adjustment bits are not evaluated by the receiver (the test transmitter sets them: minus
the sum of the phase steps of symbols 8 to 126, -2 table 18).

### Receiver (implementation, not part of the standard)

Burst detection: normalised correlation of the phase steps over preamble and training sequence
(threshold 0.6, largest within 8 samples), its argument is the carrier offset, refined by one
decision-directed pass. Sampling instant: symbol-rate line of the squared envelope over the burst.
At most 7 of 50 (DSB) or 5 of 34 (DNB) known bits wrong. Soft bits: the first of a pair is minus
the imaginary part of the derotated phase step, the second minus the real part (positive = 1).

## Channel coding

| Item | Value | Clause |
|---|---|---|
| Block code (K1+16, K1) | CRC x^16 + x^12 + x^5 + 1, register preset to ones, complemented, f(15) first | -2 8.2.3.2 |
| Tail | 4 zero bits after the block code | -2 8.3.1 |
| Mother code, rate 1/4, 16 states | G1 = 1+D+D^4, G2 = 1+D^2+D^3+D^4, G3 = 1+D+D^2+D^4, G4 = 1+D+D^3+D^4 | -2 8.2.3.1.1 |
| Puncturing to 2/3 | of the 8 mother bits of two input bits keep numbers 1, 2 and 5 | -2 8.2.3.1.2, 8.2.3.1.3 |
| Interleaver (K, a) | b4(1 + (a i) mod K) = b3(i) | -2 8.2.4.1 |
| SCH/S | 60 + 16 + 4 = 80 -> 120 bits, a = 11 | -2 8.3.1.1 |
| SCH/H, STCH | 124 + 16 + 4 = 144 -> 216 bits, a = 101 | -2 8.3.1.2 |
| SCH/F | 268 + 16 + 4 = 288 -> 432 bits (block 1 then block 2), a = 103 | -2 8.3.1.3 |
| TCH/S | 432 type-4 bits of the speech coder, scrambled only | -2 8.3.2.4 |
| Scrambler | p(k) = sum of p(k-j), j in 1,2,4,5,7,8,10,11,12,16,22,23,26,32; p(k) = e(1-k) for k = -29..0; p(-30) = p(-31) = 1; b5 = b4 + p(k), k from 1 | -2 8.2.5 |

### Colour code e(1)..e(30)

| Channel | e(1)..e(6) | e(7)..e(30) | Clause |
|---|---|---|---|
| SCH/S, SCH/H of the DSB | all 30 bits zero | | -2 8.2.5.2 |
| STCH, TCH, SCH/F, direct | 6 least significant bits of the MNI, MSB first | source address, MSB first | -3 8.2.4 |
| the same, via repeater | 6 LSB of the repeater address | source address | -4 8.2.4 |
| the same, via gateway | 6 LSB of the gateway address | source address | -5 8.2.4 |

Traffic and STCH use the addresses of the DMAC-SYNC that carried DM-SETUP, DM-CONNECT ACK or
DM-OCCUPIED of the current transmission; SCH/F those of the DMAC-SYNC that started the
fragmentation. With class DM-2-C the source is replaced by an encrypted identity, so nothing is
descrambled (-3 8.2.4).

### Speech block for the ETSI channel decoder

690 `int16` (native byte order), words 0, 115, 230, 345, 460, 575 = 0x6b21..0x6b26; type-4 bits
0-113 in words 1-114, 114-227 in 116-229, 228-341 in 231-344, 342-431 in 346-435; one = -127,
zero = +127; all else 0. Not from the standard: it is what `tetra-rx` of osmo-tetra-sq5bpf
(`src/lower_mac/tetra_lower_mac.c`, pinned commit) sends for TMO.

## PDUs (bits in transmission order, most significant first: -3 9)

### DMAC-SYNC, SCH/S (60 bits; -3 9.1.1 table 21, -4 10.1.1, -5 14.1.1)

| Field | Bits | Values |
|---|---|---|
| system code | 4 | only 1xxx is taken as direct mode (1100, 1101 known; 0xxx is TMO) (-3 9.3.29) |
| SYNC PDU type | 2 | 00 DMAC-SYNC, 01 DPRES-SYNC |
| communication type | 2 | 00 direct, 01 repeater, 10 gateway, 11 repeater and gateway |
| master/slave link flag or reserved | 1 | flag only for types 01 and 11; 1 = master link |
| gateway generated flag or reserved | 1 | not used |
| A/B channel usage | 2 | 10 = channel B |
| slot number | 2 | 00 = slot 1 |
| frame number | 5 | 1..18 |
| encryption state | 2 | 00 clear, 01 DM-2-C, 10 DM-2-A, 11 DM-2-B |
| reserved, or TVP 29 + 1 + KSG 4 + key number 5 | 39 | not read |

### DMAC-SYNC, SCH/H (124 bits; -3 table 22)

repeater / gateway address or reserved (10), fill bit indication (1), fragmentation (1), number of
SCH/F slots (4, only if fragmented), frame countdown (2), destination address type (2), destination
address (24, unless type 10), source address type (2), source address (24, unless type 10), MNI (24:
MCC 10 + MNC 14; through a gateway only when an address type is 00, -5 8.5.2.3), message type (5),
message dependent elements, DM-SDU. Address types: 00 true SSI, 01 pseudo SSI, 10 none, 11
reserved (-3 9.3.5, 9.3.27). Encryption: DM-2-C from the destination address on (the decoder reads
nothing after the frame countdown), DM-2-A the DM-SDU, DM-2-B also the destination SSI (-3 9.3.2).

### Normal burst PDUs (-3 9.2)

| PDU | Layout | Table |
|---|---|---|
| DMAC-DATA | type 00 (2), fill (1), second half stolen (1), fragmentation (1), null PDU (1), frame countdown (2), encryption (2), addresses as above, message type (5), elements, DM-SDU | 23 |
| DMAC-FRAG / END | type 01 (2), subtype 0 / 1 (1), fill (1), DM-SDU (264 bits on SCH/F) | 24, 25 |
| DMAC-U-SIGNAL | type 11 (2), second half stolen (1), U-plane data (121) | 26 |

Fill bits: a one and then zeros to the end of the block (-3 8.5.5). Fragmentation: DMAC-SYNC in the
DSB, then FRAG... END in slot 1 of following frames, or DMAC-DATA + DMAC-END in the two halves of a
stolen slot (-3 8.5.4). The fragments follow in slot 1 of consecutive frames 1 to 17, after the
frame countdown; one that is missed or does not decode discards the message (-3 8.5.4.2; the
standard would have the message type of acknowledged short data reported without its content,
which we do not do).

In a message that starts a transmission a source of type 01 is a pseudo SSI (-3 8.5.2.1.1): the
talker is then unknown until DM-INFO, and an individual call keeps its identity across the
addresses the two ends use.

### DPRES-SYNC (presence signal; -4 10.1.2, -5 14.1.2)

SCH/S: system code, PDU type 01, communication type, then 15 bits of repeater or gateway
description up to channel usage, channel state (2: 00 free, 01 occupied, 10 reserved, 11
registration). SCH/H: repeater or gateway address (10), MNI (24). The rest is not read.
Communication type 00 is managed direct mode with another layout (-4 table 2): ignored.

### Message types (-3 9.3.19) and what the decoder does

| Value | Message | Effect |
|---|---|---|
| 0 | DM-RESERVED | keeps the call; reservation time remaining 0 ends it |
| 1, 2, 3, 16-20, 24 | SDS OCCUPIED, timing, TX REQUEST/ACCEPT, PREEMPT, PRE ACCEPT, REJECT, SDS ACK | keep the call alive |
| 8, 9, 12, 13 | DM-SETUP, SETUP PRES, CONNECT ACK, OCCUPIED | start or continue a call, set timing and colour code |
| 10 | DM-CONNECT | keep alive |
| 11 | DM-DISCONNECT | ends the call, with the disconnect cause (-3 9.7.7) |
| 14 | DM-RELEASE | ends the call |
| 15 | DM-TX CEASED | the transmission is over, the call stays |
| 21 | DM-INFO | talking party (information type 000, or 010: -5 table 7) |
| 22, 23 | DM-SDS UDATA, DATA | short data or status event |
| 25 | gateway specific | subtype 00011 (DM-GRELEASE) ends the call (-5 14.6.1) |

### Message elements

| Message | Message dependent elements, then DM-SDU | Table |
|---|---|---|
| SETUP, CONNECT ACK, OCCUPIED | timing 1, LCH 1, pre-emption 1, power class 3, power control 1, reserved 2, dual watch 1, two-frequency 1, circuit mode type 4 (0000 speech), reserved 4, priority 2 (21 bits); SDU: end-to-end encryption 1, call type 1 (1 = group), external source 1, reserved 2 | -3 31, 35, 36 |
| SETUP PRES | reserved 3, power class 3, ... same length and positions from the power class on | -3 32 |
| RESERVED | reservation type 1, reservation time remaining 6, ... | -3 27 |
| RELEASE | release cause 4, extension 5 if 1111 (values also -4 table 4, -5 tables 29, 30) | -3 37, 9.7.15, 9.7.15A |
| DISCONNECT | disconnect cause 4 | -3 34, 9.7.7 |
| INFO | information type 3, calling party TSI 48 (MNI 24, SSI 24) | -3 44 |
| SDS UDATA / DATA | time remaining 4, transaction type 1, priority 2, FCS flag 1; SDU: additional addressing flag 1, [type 4; 0001: calling party TSI 48], SDTI 4, data, [FCS 32] | -3 45, 46 |

SDTI (-3 9.7.16): 0000/0001/0010 user data of 16/32/64 bits, 0011 length (11) and user data 4,
0100 precoded status (16). User data 4 starts with a protocol identifier (8). Text is decoded for
0x02 and 0x09 (1 reserved bit, coding scheme 7, text; 392-2 table 29.27) and 0x82 and 0x89 SDS-TL
transfer (message type 4 = 0, report request 2, short form 1, storage 1, reference 8, optional
storage fields, time stamp used 1, coding scheme 7, optional time stamp 24, text; tables 29.14,
29.28). Coding schemes: 1 Latin-1, 26 UCS-2 (table 29.29).

## Slot timing and the traffic channel

A DSB with slot number TN and frame number FN puts slot 1 of frame FN at (TN - 1) slots before it
(-3 9.3.11, 9.3.25). A DNB is traffic only within 32 samples of a multiple of a frame from there,
not in frame 18, once per frame, while the call transmits, and not much weaker than its DSBs. Each
channel (A, B) and link numbers its own slots (-3 8.4.1.3, -5 8.5.2.1.4). Through a repeater the
downlink (slave link) is preferred, the uplink used when the downlink is not heard for 2 s.

A call ends on DM-RELEASE, DM-DISCONNECT, a reservation at zero, gateway release, a set-up of
other parties on the same channel, or 4 s without any sign of it (occupation and reservation
messages come every 6 frames, -3 8.4.5).

## Unclear or not covered

- **Stolen half slot.** With only the first half stolen, the second is half a slot of speech with
  its own coding (-2 8.3.2.5 refers to EN 300 395-2). The ETSI channel decoder's input has no way to
  say so, and `tetra-rx` sends nothing for stolen slots either: such a slot is counted, not played.
- **Layouts from `pdftotext`.** Tables 15-22 and 31-47 were read from the text conversion; lost
  columns could not be checked against the printed page. Conditional columns are followed as the
  remarks say.
- **Additional address types** other than 0001 in short data (gateway) are not decoded: their
  values are only given by reference.
- **FCS** of short data is removed, not verified (-3 annex B).
- **Text schemes** other than Latin-1 and UCS-2 (including the 7-bit alphabet) are not decoded.
- **Nothing was received on air.** The decoder is tested only against our own transmitter, written
  from the same standard, and the shared coding against osmo-tetra's TMO burst.
