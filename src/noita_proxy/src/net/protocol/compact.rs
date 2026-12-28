//! Abbreviate context already confirmed by Hello/Welcome. The context
//! identifier is public framing metadata, not an authenticator. The caller
//! must still obtain the sender from the transport and check its membership.
use super::{Fault, HEADER, Header, Kind, MAX_FRAME, Run, SUPPORT};
use ring::digest::{SHA256, digest};

const MARK: u8 = 0xf5;
pub(in crate::net) const SHORT: usize = 26;

impl Kind {
    fn established(self) -> bool {
        matches!(
            self,
            Kind::Reliable | Kind::Realtime | Kind::Ack | Kind::Gap | Kind::Batch | Kind::Visual
        )
    }
}

fn context(run: Run, sender: u64, target: u64) -> [u8; 16] {
    let mut bytes = [0u8; 40];
    bytes[..8].copy_from_slice(b"FEW5ctx1");
    for (out, word) in bytes[8..]
        .chunks_exact_mut(8)
        .zip([run.session, run.epoch, sender, target])
    {
        out.copy_from_slice(&word.to_le_bytes());
    }
    digest(&SHA256, &bytes).as_ref()[..16].try_into().unwrap()
}

pub(in crate::net) fn header_size(sequence: u64, ack: u64) -> usize {
    if u32::try_from(sequence | ack).is_ok() {
        SHORT
    } else {
        HEADER
    }
}

impl Header {
    /// Correlation tag for opted-in lab telemetry, never an identity check.
    pub(in crate::net) fn trace_stream(&self) -> u64 {
        let marker = context(self.run, self.sender, self.target);
        u64::from_le_bytes(marker[..8].try_into().unwrap())
    }

    pub(in crate::net) fn is_short(data: &[u8]) -> bool {
        data.first() == Some(&MARK)
    }

    pub(in crate::net) fn send_record(self, body: &[u8]) -> Vec<u8> {
        if !self.kind.established()
            || self.features != SUPPORT
            || header_size(self.sequence, self.ack) != SHORT
        {
            return self.write(body);
        }
        let mut bytes = Vec::with_capacity(SHORT + body.len());
        bytes.push(MARK);
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(&context(self.run, self.sender, self.target));
        bytes.extend_from_slice(&(self.sequence as u32).to_le_bytes());
        bytes.extend_from_slice(&(self.ack as u32).to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    pub(in crate::net) fn parse_record(
        data: &[u8],
        run: Run,
        sender: u64,
        target: u64,
    ) -> Result<(Self, &[u8]), Fault> {
        if !Self::is_short(data) {
            return Self::parse(data);
        }
        if !(SHORT..=MAX_FRAME - HEADER + SHORT).contains(&data.len())
            || sender == 0
            || target == 0
            || run.session == 0
            || run.epoch == 0
        {
            return Err(Fault::Malformed);
        }
        let kind = Kind::read(data[1])?;
        if !kind.established() || data[2..18] != context(run, sender, target) {
            return Err(Fault::Malformed);
        }
        let read = |i: usize| u64::from(u32::from_le_bytes(data[i..i + 4].try_into().unwrap()));
        Self {
            kind,
            features: SUPPORT,
            run,
            sender,
            target,
            sequence: read(18),
            ack: read(22),
        }
        .validate(&data[SHORT..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: Kind) -> Header {
        Header {
            kind,
            features: SUPPORT,
            run: Run {
                session: 1,
                epoch: 2,
            },
            sender: 3,
            target: 4,
            sequence: 5,
            ack: 6,
        }
    }

    #[test]
    fn lab_position_stamp_scopes_each_direction_and_run() {
        let h = record(Kind::Realtime);
        let tag = h.trace_stream();
        assert_eq!(
            tag,
            Header {
                ack: 42,
                sequence: u32::MAX as u64 + 1,
                ..h
            }
            .trace_stream()
        );
        assert_ne!(
            tag,
            Header {
                sender: 4,
                target: 3,
                ..h
            }
            .trace_stream()
        );
        assert_ne!(
            tag,
            Header {
                run: Run {
                    session: 8,
                    epoch: 2
                },
                ..h
            }
            .trace_stream()
        );
        assert_ne!(
            tag,
            Header {
                run: Run {
                    session: 1,
                    epoch: 3
                },
                ..h
            }
            .trace_stream()
        );
    }

    #[test]
    fn exact_short_vector_and_rejection_of_wrong_contexts() {
        let header = record(Kind::Realtime);
        let wire = header.send_record(&[42]);
        // Independently calculated with Python hashlib and struct.pack("<4Q",1,2,3,4).
        assert_eq!(wire,b"\xf5\x03\x01\xff\x29\x21\x20\xc4\xb0\xeb\x86\x85\xc7\xd6\x56\xbc\x7f\x84\x05\0\0\0\x06\0\0\0\x2a");
        let read = |data: &[u8]| Header::parse_record(data, header.run, 3, 4).map(|p| p.0);
        assert_eq!(read(&wire), Ok(header));
        for n in 0..wire.len() {
            assert!(read(&wire[..n]).is_err());
        }
        for i in 2..18 {
            let mut bad = wire.clone();
            bad[i] ^= 1;
            assert!(read(&bad).is_err());
        }
        for (session, epoch, sender, target) in [
            (0, 2, 3, 4),
            (1, 0, 3, 4),
            (1, 2, 3, 0),
            (1, 2, 0, 4),
            (7, 2, 3, 4),
            (1, 7, 3, 4),
            (1, 2, 7, 4),
            (1, 2, 3, 7),
            (1, 2, 4, 3),
        ] {
            assert!(Header::parse_record(&wire, Run { session, epoch }, sender, target).is_err());
        }
        let mut bad = wire.clone();
        bad[18..22].fill(0);
        assert!(read(&bad).is_err());
        for kind in [0, 1, 5, 6, 10, 11, 12, 13, 14, 255] {
            let mut bad = wire[..SHORT].to_vec();
            bad[1] = kind;
            assert!(read(&bad).is_err());
        }
        assert!(read(&header.send_record(&vec![1; MAX_FRAME - HEADER + 1])).is_err());
    }

    #[test]
    fn each_established_kind_round_trips_at_both_counter_boundaries() {
        let max = u64::from(u32::MAX);
        for kind in [
            Kind::Reliable,
            Kind::Realtime,
            Kind::Visual,
            Kind::Batch,
            Kind::Ack,
            Kind::Gap,
        ] {
            let control = matches!(kind, Kind::Ack | Kind::Gap);
            let payload = vec![42; if control { 0 } else { 10 }];
            for (seq, ack) in [
                (1, 0),
                (max, max),
                (max + 1, max),
                (max, max + 1),
                (u64::MAX, u64::MAX),
            ] {
                let mut header = record(kind);
                header.sequence = if control { 0 } else { seq };
                header.ack = ack;
                let wire = header.send_record(&payload);
                let short = header.sequence <= max && ack <= max;
                assert_eq!(
                    wire.len() - payload.len(),
                    if short { SHORT } else { HEADER }
                );
                assert_eq!(Header::is_short(&wire), short);
                assert_eq!(
                    Header::parse_record(&wire, header.run, 3, 4),
                    Ok((header, payload.as_slice()))
                );
            }
        }
        for kind in [
            Kind::Hello,
            Kind::Welcome,
            Kind::Roster,
            Kind::RosterAck,
            Kind::Removed,
            Kind::Rebind,
            Kind::Resync,
            Kind::Reject,
        ] {
            let header = record(kind);
            assert_eq!(header.send_record(&[]), header.write(&[]));
        }
    }
}
