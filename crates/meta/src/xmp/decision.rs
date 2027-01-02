//! Conservative scalar provenance for explicit metadata reads only.
//!
//! The ordinary parser still owns all metadata authority. A witness is available only when
//! a complete ordinary projection agrees exactly with a single, resolved RDF description.
use super::{DM_NS, LC_NS, TS_NS, XmpData};
use quick_xml::encoding::Decoder;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceResolver, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use std::collections::HashSet;

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XMP_META_NS: &str = "adobe:ns:meta/";
const XAP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const KEYS: [&str; 4] = ["xmp:Rating", "lc:flag", "ts:Pick", "xmpDM:pick"];
const MAX_PACKET_BYTES: usize = 4 << 20;
const MAX_DEPTH: usize = 64;
const MAX_ATTRIBUTES: usize = 4096;
const MAX_SCALAR_BYTES: usize = 64;
const MAX_SUBJECT_BYTES: usize = 512;

/// A transient, scalar-only witness of the exact properties the ordinary projection saw.
/// Values are not an interpretation of precedence, nor a recommendation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionScalars {
    pub rating: u8,
    pub private: Option<String>,
    pub legacy: Option<String>,
    pub standard: String,
}

fn bound(ns: &ResolveResult<'_>, uri: &str) -> bool {
    matches!(ns, ResolveResult::Bound(Namespace(value)) if *value == uri.as_bytes())
}

fn field(ns: &ResolveResult<'_>, local: &[u8]) -> Option<usize> {
    match local {
        b"Rating" if bound(ns, XAP_NS) => Some(0),
        b"flag" if bound(ns, LC_NS) => Some(1),
        b"Pick" if bound(ns, TS_NS) => Some(2),
        b"pick" if bound(ns, DM_NS) => Some(3),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Frame {
    Envelope,
    Rdf,
    Description(usize),
    Property(usize),
    Other,
}

#[derive(Default)]
struct Witness {
    values: [Option<String>; 4],
    owner: Option<usize>,
    stack: Vec<Frame>,
    descriptions: usize,
    root_seen: bool,
    rdf_seen: bool,
    declaration_seen: bool,
}

impl Witness {
    fn stated(&mut self, index: usize, owner: usize, value: String) -> Option<()> {
        // Never collapse repeated values, even equal aliases, or assemble different descriptions.
        if value.len() > MAX_SCALAR_BYTES || self.values[index].is_some() || self.owner.is_some_and(|old| old != owner) {
            return None;
        }
        self.owner = Some(owner);
        self.values[index] = Some(value);
        Some(())
    }

    fn frame(&mut self, ns: &ResolveResult<'_>, local: &[u8]) -> Option<Frame> {
        let parent = self.stack.last().copied();
        if let Some(index) = field(ns, local) {
            let Some(Frame::Description(owner)) = parent else { return None };
            self.stated(index, owner, String::new())?;
            return Some(Frame::Property(index));
        }
        if matches!(parent, Some(Frame::Property(_))) {
            return None; // no arrays, resources, or nested qualifiers in a scalar
        }
        if parent.is_none() {
            if self.root_seen {
                return None;
            }
            self.root_seen = true;
            if bound(ns, XMP_META_NS) && matches!(local, b"xmpmeta" | b"xapmeta") {
                return Some(Frame::Envelope);
            }
        }
        if bound(ns, RDF_NS) && local == b"RDF" {
            if self.rdf_seen || !matches!(parent, None | Some(Frame::Envelope)) {
                return None;
            }
            self.rdf_seen = true;
            return Some(Frame::Rdf);
        }
        if matches!(parent, Some(Frame::Rdf)) && bound(ns, RDF_NS) && local == b"Description" {
            self.descriptions += 1;
            return Some(Frame::Description(self.descriptions));
        }
        match parent {
            Some(Frame::Description(_) | Frame::Other) => Some(Frame::Other),
            _ => None, // one envelope and one graph, not RDF-like markup outside the graph
        }
    }

    fn start(&mut self, resolver: &NamespaceResolver, decoder: Decoder, e: &BytesStart<'_>) -> Option<Frame> {
        if self.stack.len() >= MAX_DEPTH {
            return None;
        }
        let (ns, local) = resolver.resolve_element(e.name());
        if matches!(ns, ResolveResult::Unknown(_)) {
            return None;
        }
        let frame = self.frame(&ns, local.as_ref())?;
        self.attributes(resolver, decoder, e, frame)?;
        Some(frame)
    }

    fn attributes(&mut self, resolver: &NamespaceResolver, decoder: Decoder, e: &BytesStart<'_>, frame: Frame) -> Option<()> {
        let mut raw_names = HashSet::new();
        let mut expanded_names = HashSet::new();
        for attr in e.attributes().with_checks(false) {
            let attr = attr.ok()?;
            if raw_names.len() >= MAX_ATTRIBUTES || !raw_names.insert(attr.key.0) {
                return None;
            }
            let value = attr.decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder).ok()?;
            let raw = attr.key.as_ref();
            if raw == b"xmlns" || raw.starts_with(b"xmlns:") {
                continue;
            }
            let (ns, local) = resolver.resolve_attribute(attr.key);
            let namespace = match &ns {
                ResolveResult::Unknown(_) => return None,
                ResolveResult::Bound(Namespace(uri)) => Some(uri.to_vec()),
                ResolveResult::Unbound => None,
            };
            if !expanded_names.insert((namespace, local.as_ref().to_vec())) {
                return None;
            }
            self.attribute(frame, &ns, local.as_ref(), &value)?;
        }
        Some(())
    }

    fn attribute(&mut self, frame: Frame, ns: &ResolveResult<'_>, local: &[u8], value: &str) -> Option<()> {
        if matches!(frame, Frame::Property(_)) || (bound(ns, XML_NS) && !matches!(frame, Frame::Other)) {
            return None;
        }
        if let Some(index) = field(ns, local) {
            let Frame::Description(owner) = frame else { return None };
            if value.len() > MAX_SCALAR_BYTES {
                return None;
            }
            return self.stated(index, owner, value.to_owned());
        }
        // We only admit an ordinary direct description (possibly anonymous). An RDF
        // context-changing attribute on any ancestor defeats the simple subject proof.
        if bound(ns, RDF_NS)
            && !matches!(frame, Frame::Other)
            && (!matches!(frame, Frame::Description(_)) || local != b"about" || value.len() > MAX_SUBJECT_BYTES)
        {
            return None;
        }
        Some(())
    }

    fn text(&mut self, text: &str) -> Option<()> {
        match self.stack.last().copied() {
            Some(Frame::Property(index)) => {
                let value = self.values[index].as_mut()?;
                if value.len().saturating_add(text.len()) > MAX_SCALAR_BYTES {
                    return None;
                }
                value.push_str(text);
            }
            Some(Frame::Other) => {}
            _ if text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) => {}
            _ => return None,
        }
        Some(())
    }

    fn reference(&mut self, reference: &BytesRef<'_>) -> Option<()> {
        let ch = if let Some(ch) = reference.resolve_char_ref().ok()? {
            ch
        } else {
            match reference.as_ref() {
                b"amp" => '&',
                b"lt" => '<',
                b"gt" => '>',
                b"quot" => '"',
                b"apos" => '\'',
                _ => return None,
            }
        };
        self.text(ch.encode_utf8(&mut [0; 4]))
    }

    fn end(&mut self, frame: Frame) {
        if let Frame::Property(index) = frame {
            self.values[index] = self.values[index].take().map(|body| body.trim().to_owned());
        }
    }

    fn finish(self) -> Option<[Option<String>; 4]> {
        (self.root_seen && self.rdf_seen && self.stack.is_empty()).then_some(self.values)
    }
}

fn witness(packet: &str) -> Option<[Option<String>; 4]> {
    if packet.len() > MAX_PACKET_BYTES {
        return None;
    }
    let mut scan = Witness::default();
    let mut reader = NsReader::from_str(packet.trim_start_matches('\u{feff}'));
    reader.config_mut().check_end_names = true;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let frame = scan.start(reader.resolver(), reader.decoder(), &e)?;
                scan.stack.push(frame);
            }
            Event::Empty(e) => {
                let frame = scan.start(reader.resolver(), reader.decoder(), &e)?;
                scan.end(frame);
            }
            Event::End(_) => {
                let frame = scan.stack.pop()?;
                scan.end(frame);
            }
            Event::Text(e) => scan.text(std::str::from_utf8(&e).ok()?)?,
            Event::CData(e) if matches!(scan.stack.last(), Some(Frame::Property(_) | Frame::Other)) => scan.text(std::str::from_utf8(&e).ok()?)?,
            Event::GeneralRef(e) if matches!(scan.stack.last(), Some(Frame::Property(_) | Frame::Other)) => scan.reference(&e)?,
            Event::Decl(e) if !scan.root_seen && !scan.declaration_seen => {
                if e.version().ok()?.as_ref() != b"1.0" {
                    return None;
                }
                scan.declaration_seen = true;
            }
            Event::PI(_) if scan.stack.is_empty() => {} // XMP packet boundary processing instructions
            Event::Comment(_) if !matches!(scan.stack.last(), Some(Frame::Property(_))) => {}
            Event::Eof => return scan.finish(),
            _ => return None,
        }
    }
}

pub(super) fn project(packet: &str, data: &XmpData) -> Option<DecisionScalars> {
    let raw = witness(packet)?;
    // Presence, absence, cardinality and literal text must all agree with the exact
    // ordinary projection used by the command; otherwise we cannot claim its source.
    for (key, value) in KEYS.into_iter().zip(&raw) {
        match (data.properties.get(key), value) {
            (None, None) => {}
            (Some(projected), Some(value)) if projected.as_slice() == std::slice::from_ref(value) => {}
            _ => return None,
        }
    }
    let [rating, private, legacy, standard] = raw;
    let rating = rating?.parse::<u8>().ok().filter(|r| *r <= 5)?;
    if data.metadata.rating != Some(rating as i8) {
        return None;
    }
    Some(DecisionScalars { rating, private, legacy, standard: standard? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_xmp_with_decision_witness;

    fn packet(body: &str) -> String {
        format!(
            r#"<r:RDF xmlns:r="{RDF_NS}" xmlns:a="{XAP_NS}" xmlns:p="{LC_NS}" xmlns:l="{TS_NS}" xmlns:d="{DM_NS}">{body}</r:RDF>"#
        )
    }

    #[test]
    fn explicit_witness_resolves_scalar_aliases_and_real_absence() {
        let attrs = packet(r#"<r:Description r:about="" a:Rating="4" p:flag="pick" l:Pick="pick" d:pick="-1"/>"#);
        let (_, got) = parse_xmp_with_decision_witness(&attrs).unwrap();
        assert_eq!(
            got,
            Some(DecisionScalars { rating: 4, private: Some("pick".into()), legacy: Some("pick".into()), standard: "-1".into() })
        );
        let body = packet(r#"<r:Description a:Rating="2" l:Pick="reject"><d:pick>0</d:pick></r:Description>"#);
        let (_, got) = parse_xmp_with_decision_witness(&body).unwrap();
        assert_eq!(got, Some(DecisionScalars { rating: 2, private: None, legacy: Some("reject".into()), standard: "0".into() }));
    }

    #[test]
    fn explicit_witness_abstains_on_foreign_context_or_duplicate_authority() {
        let wrong_uri = "http://ns.adobe.com/xap/1.0/DynamicMedia/";
        let bad = [
            packet(&format!(r#"<r:Description a:Rating="4" p:flag="pick" xmlns:z="{wrong_uri}" z:pick="-1"/>"#)),
            packet(r#"<r:Description a:Rating="4" p:flag="pick" xml:lang="en" d:pick="-1"/>"#),
            packet(r#"<r:Description a:Rating="4" p:flag="pick" r:nodeID="other" d:pick="-1"/>"#),
            packet(r#"<r:Description a:Rating="4" p:flag="pick"><d:pick r:resource="-1"/></r:Description>"#),
            packet(r#"<r:Description a:Rating="4" p:flag="pick"><d:pick>-1</d:pick><d:pick>-1</d:pick></r:Description>"#),
            packet(&format!(r#"<r:Description a:Rating="4" p:flag="pick" d:pick="-1" xmlns:z="{DM_NS}" z:pick="-1"/>"#)),
            packet(r#"<r:Description r:about="" a:Rating="4" p:flag="pick"/><r:Description r:about="" d:pick="-1"/>"#),
            packet(r#"<r:Description a:Rating="4" l:Pick="pick" d:pick="-1"><a:Ignored p:flag="pick"/></r:Description>"#),
            packet(r#"<r:Description a:Rating="4" l:Pick="pick" d:pick="-1" lc:flag="pick"/>"#),
        ];
        for packet in bad {
            let (_, got) = parse_xmp_with_decision_witness(&packet).unwrap();
            assert!(got.is_none(), "{packet}");
        }
        let spoof = format!(
            r#"<x:xmpmeta xmlns:x="{XMP_META_NS}" xmlns:r="{RDF_NS}" xmlns:p="{LC_NS}"><r:Description p:flag="pick"/>{}</x:xmpmeta>"#,
            packet(r#"<r:Description a:Rating="4" l:Pick="pick" d:pick="-1"/>"#)
        );
        let (_, got) = parse_xmp_with_decision_witness(&spoof).unwrap();
        assert!(got.is_none());
    }

    #[test]
    fn explicit_witness_refuses_inherited_base_and_bounds() {
        let good = packet(r#"<r:Description a:Rating="4" p:flag="pick" d:pick="-1"/>"#);
        let ancestor = format!(r#"<x:xmpmeta xmlns:x="{XMP_META_NS}" xml:base="urn:other">{good}</x:xmpmeta>"#);
        assert!(witness(&ancestor).is_none());
        let large = format!("{}{}", " ".repeat(MAX_PACKET_BYTES), good);
        assert!(witness(&large).is_none());
        assert!(witness(&format!("{good}{good}")).is_none());
        assert!(witness(&format!("junk{good}")).is_none());
        let nested = packet(&format!(
            r#"<r:Description a:Rating="4" p:flag="pick" d:pick="-1">{}x{}</r:Description>"#,
            "<a:n>".repeat(MAX_DEPTH),
            "</a:n>".repeat(MAX_DEPTH)
        ));
        assert!(witness(&nested).is_none());
    }

    #[test]
    fn explicit_witness_requires_exact_tolerant_projection_even_for_absence() {
        let packet = packet(r#"<r:Description a:Rating="4" l:Pick="pick" d:pick="-1"/>"#);
        let mut d = crate::parse_xmp(&packet).unwrap();
        assert!(project(&packet, &d).is_some());
        d.properties.insert("lc:flag".into(), vec!["pick".into()]);
        assert!(project(&packet, &d).is_none());
        d.properties.remove("lc:flag");
        d.properties.insert("xmpDM:pick".into(), vec!["-1".into(), "-1".into()]);
        assert!(project(&packet, &d).is_none());
        d.properties.insert("xmpDM:pick".into(), vec!["-1".into()]);
        d.metadata.rating = Some(5);
        assert!(project(&packet, &d).is_none());
    }
}
