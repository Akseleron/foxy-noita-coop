//! Optional capture of isolated pair and squad tests. The same per-run
//! correlation tag as the position observer distinguishes relayed copies.
//! No payloads, network addresses, player IDs or persistent identifiers.
//! The lab confirms marker counts against native bolt and full packet traces.
//! This shallow match is diagnostic only. It never routes or admits an RPC.
use super::super::{Header, Instant, NetMsg, Queued, protocol};

fn fire(msg: &NetMsg) -> bool {
    const KEY: &[u8] = b"\xc3key\xc4fire";
    const VALUE: &[u8] = b"\xc5value";
    let NetMsg::ModRaw { data } = msg else {
        return false;
    };
    let Some(fields) = data.strip_prefix(&[240, 27, 29]) else {
        return false;
    };
    let Some(value) = fields
        .strip_prefix(KEY)
        .or_else(|| fields.strip_suffix(KEY))
    else {
        return false;
    };
    value.starts_with(VALUE) && value.len() > VALUE.len()
}

pub(super) fn queued_fire(data: &[u8]) -> bool {
    if data.len() > 4096 || !matches!(lz4_flex::block::uncompressed_size(data), Ok((1..=4096, _))) {
        return false;
    }
    protocol::decode(data).is_ok_and(|msg| fire(&msg))
}

/// Called only on first admission of the last fragment or complete batch.
/// Numbering matches the existing FEW5 record and index within that record.
pub(in crate::net::session) fn admitted(
    item: &Queued,
    header: &Header,
    index: usize,
    bytes: usize,
    flight: usize,
    wait: &mut Option<super::wait::Ledger>,
) {
    if item.kind == "lua_rpc"
        && tracing::enabled!(target: "foxy_order", tracing::Level::DEBUG)
        && queued_fire(&item.data)
    {
        tracing::debug!(target:"foxy_order",
            "shot tx seq={} index={} queue_us={} record={} flight={} stream={:016x}",
            header.sequence, index, Instant::now().saturating_duration_since(item.at).as_micros(),
            bytes, flight, header.trace_stream());
        if let Some(wait) = wait {
            wait.admitted(item.at, header, index);
        }
    }
}

pub(in crate::net::session) fn received(header: &Header, messages: &[NetMsg]) {
    if tracing::enabled!(target: "foxy_order", tracing::Level::DEBUG) {
        for (index, msg) in messages.iter().enumerate() {
            if fire(msg) {
                tracing::debug!(target:"foxy_order", "shot rx seq={} index={} stream={:016x}",
                    header.sequence, index, header.trace_stream());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_orders_of_the_two_bitser_fields_are_recognized_only_for_diagnostics() {
        for data in [
            b"\xf0\x1b\x1d\xc3key\xc4fire\xc5value\x1b".to_vec(),
            b"\xf0\x1b\x1d\xc5value\x1b\xc3key\xc4fire".to_vec(),
        ] {
            let frame = NetMsg::ModRaw { data: data.clone() };
            assert!(fire(&frame));
            assert!(queued_fire(&protocol::encode(&frame)));
            assert!(!fire(&NetMsg::PlayerFrame { data: data.clone() }));
            let mut opaque = data.clone();
            opaque[1] = 28;
            assert!(!fire(&NetMsg::ModRaw { data: opaque }));
            let mut large = data;
            large.extend([0; 5000]);
            assert!(!queued_fire(&protocol::encode(&NetMsg::ModRaw {
                data: large
            })));
        }
        assert!(!queued_fire(b"x"));
        assert!(!queued_fire(&[255; 8]));
        assert!(!fire(&NetMsg::ModRaw {
            data: b"\xf0\x1b\x1d\xc3key\xc4fire".to_vec()
        }));
    }
}
