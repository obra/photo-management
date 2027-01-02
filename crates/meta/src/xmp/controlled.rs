//! Only two controlled URI properties are carried into freshly generated XMP.
//!
//! This is metadata fidelity, not a rights decision. Unknown/absent is not permission. The ordinary XMP
//! reader is deliberately tolerant: it canonicalizes bound namespace names but retains unbound QNames.
//! A narrow namespace-resolved reader extracts the actual two scalar properties directly. It never projects
//! a separate tolerant tree's potentially different value into a trusted controlled property.
use super::{Metadata, XmpData};
use quick_xml::encoding::Decoder;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceResolver, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use std::collections::HashSet;

pub(super) const PLUS_NS: &str = "http://ns.useplus.org/ldf/xmp/1.0/";
const IPTC_NS: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XMP_NS: &str = "adobe:ns:meta/";
const BASES: [&str; 2] = ["ns.useplus.org/ldf/vocab/", "cv.iptc.org/newscodes/digitalsourcetype/"];
const MAX_VALUE_BYTES: usize = 512;

/// Keep only a bounded identifier in the governing property's vocabulary. Future codes are carried
/// opaquely, never resolved or interpreted as consent. In particular, a foreign/private URL, path,
/// query or fragment is not copied into an otherwise location-stripped export.
fn controlled_uri(index: usize, value: &str) -> Option<&str> {
    let rest = value.strip_prefix("http://").or_else(|| value.strip_prefix("https://"))?.strip_prefix(BASES[index])?;
    let term = if index == 0 { rest.strip_prefix("DMI-")? } else { rest };
    (!term.is_empty() && term.len() <= 128 && term.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))).then_some(value)
}

fn field(ns: &ResolveResult<'_>, local: &[u8]) -> Option<usize> {
    match (ns, local) {
        (ResolveResult::Bound(Namespace(uri)), b"DataMining") if *uri == PLUS_NS.as_bytes() => Some(0),
        (ResolveResult::Bound(Namespace(uri)), b"DigitalSourceType") if *uri == IPTC_NS.as_bytes() => Some(1),
        _ => None,
    }
}

fn is_rdf(ns: &ResolveResult<'_>, local: &[u8], name: &[u8]) -> bool {
    matches!(ns, ResolveResult::Bound(Namespace(uri)) if *uri == RDF_NS.as_bytes()) && local == name
}

fn is_xmpmeta(ns: &ResolveResult<'_>, local: &[u8]) -> bool {
    matches!(ns, ResolveResult::Bound(Namespace(uri)) if *uri == XMP_NS.as_bytes()) && matches!(local, b"xmpmeta" | b"xapmeta")
}

#[derive(Clone, Copy)]
enum Frame {
    XmpMeta,
    Rdf,
    Description,
    Controlled { index: usize, resource: bool },
    Other,
}

struct Witness {
    // Saturation suffices: cardinality is at most one.
    counts: [u8; 2],
    valid: [bool; 2],
    values: [Option<String>; 2],
    stack: Vec<Frame>,
    rdf_seen: bool,
}

impl Witness {
    fn count(&mut self, index: usize) {
        self.counts[index] = self.counts[index].saturating_add(1);
    }

    fn stated(&mut self, index: usize, value: &str) {
        self.values[index] = controlled_uri(index, value).map(str::to_owned);
        self.valid[index] &= self.values[index].is_some();
    }

    fn start(&mut self, resolver: &NamespaceResolver, decoder: Decoder, e: &BytesStart<'_>) -> Option<Frame> {
        let mut names = HashSet::new();
        for attr in e.attributes().with_checks(false) {
            if !names.insert(attr.ok()?.key.0) {
                return None;
            }
        }
        let parent = self.stack.last().copied();
        if let Some(Frame::Controlled { index, .. }) = parent {
            self.valid[index] = false; // a controlled property cannot be an array or struct
        }
        let (ns, local) = resolver.resolve_element(e.name());
        if matches!(ns, ResolveResult::Unknown(_)) {
            return None;
        }
        let local = local.as_ref();
        if parent.is_none() && is_xmpmeta(&ns, local) {
            return Some(Frame::XmpMeta);
        }
        // Only the RDF graph at packet root or directly within its XMP envelope is authoritative.
        if is_rdf(&ns, local, b"RDF") {
            if self.rdf_seen || !matches!(parent, None | Some(Frame::XmpMeta)) {
                return None;
            }
            self.rdf_seen = true;
            return Some(Frame::Rdf);
        }
        if matches!(parent, Some(Frame::Rdf)) && is_rdf(&ns, local, b"Description") {
            self.description_attributes(resolver, decoder, e)?;
            return Some(Frame::Description);
        }
        if matches!(parent, Some(Frame::Description))
            && let Some(index) = field(&ns, local)
        {
            self.count(index);
            let resource = self.resource_attribute(resolver, decoder, e, index)?;
            if !resource {
                self.values[index] = Some(String::new());
            }
            return Some(Frame::Controlled { index, resource });
        }
        Some(Frame::Other)
    }

    fn description_attributes(&mut self, resolver: &NamespaceResolver, decoder: Decoder, e: &BytesStart<'_>) -> Option<()> {
        // The tolerant parser already limits document/node/namespace complexity. Repeated controlled
        // properties are counted here, and resolved attributes never inherit the default namespace.
        for attr in e.attributes().with_checks(false) {
            let attr = attr.ok()?;
            let (ns, local) = resolver.resolve_attribute(attr.key);
            if matches!(ns, ResolveResult::Unknown(_)) {
                return None;
            }
            if let Some(index) = field(&ns, local.as_ref()) {
                self.count(index);
                if attr.value.len() <= MAX_VALUE_BYTES {
                    self.stated(index, &attr.decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder).ok()?);
                } else {
                    self.valid[index] = false;
                }
            }
        }
        Some(())
    }

    fn resource_attribute(&mut self, resolver: &NamespaceResolver, decoder: Decoder, e: &BytesStart<'_>, index: usize) -> Option<bool> {
        let mut resource = false;
        for attr in e.attributes().with_checks(false) {
            let attr = attr.ok()?;
            let raw = attr.key.as_ref();
            if raw == b"xmlns" || raw.starts_with(b"xmlns:") {
                continue;
            }
            let (ns, local) = resolver.resolve_attribute(attr.key);
            if !resource && is_rdf(&ns, local.as_ref(), b"resource") {
                resource = true;
                if attr.value.len() <= MAX_VALUE_BYTES {
                    self.stated(index, &attr.decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder).ok()?);
                } else {
                    self.valid[index] = false;
                }
            } else {
                self.valid[index] = false; // unknown attributes, qualifiers, or a repeated resource
            }
        }
        Some(resource)
    }

    fn text(&mut self, text: &str) {
        let Some(Frame::Controlled { index, resource }) = self.stack.last().copied() else { return };
        if resource {
            self.valid[index] &= text.trim().is_empty(); // no resource-plus-body ambiguity
        } else if self.valid[index]
            && let Some(value) = &mut self.values[index]
        {
            if value.len().saturating_add(text.len()) <= MAX_VALUE_BYTES {
                value.push_str(text);
            } else {
                self.valid[index] = false;
            }
        }
    }

    fn reference(&mut self, reference: &BytesRef<'_>) -> Option<()> {
        if !matches!(self.stack.last(), Some(Frame::Controlled { .. })) {
            return Some(());
        }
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
        self.text(ch.encode_utf8(&mut [0; 4]));
        Some(())
    }

    fn end(&mut self, frame: Frame) {
        if let Frame::Controlled { index, resource: false } = frame {
            let body = self.values[index].take().unwrap_or_default();
            self.stated(index, body.trim());
        }
    }

    fn finish(mut self) -> Option<[Option<String>; 2]> {
        if !self.stack.is_empty() {
            return None;
        }
        for (i, value) in self.values.iter_mut().enumerate() {
            if !self.valid[i] || self.counts[i] != 1 {
                *value = None;
            }
        }
        Some(self.values)
    }
}

fn witness(packet: &str) -> Option<[Option<String>; 2]> {
    let mut scan = Witness { counts: [0; 2], valid: [true; 2], values: Default::default(), stack: Vec::new(), rdf_seen: false };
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
            Event::Text(e) => scan.text(std::str::from_utf8(&e).ok()?),
            Event::CData(e) => scan.text(std::str::from_utf8(&e).ok()?),
            Event::GeneralRef(e) => scan.reference(&e)?,
            Event::DocType(_) => return None,
            Event::Eof => return scan.finish(),
            _ => {}
        }
    }
}

pub(super) fn project(packet: &str, data: &mut XmpData) {
    // Avoid even a second scan of the usual packet; this is just a cheap lexical hint, not authority.
    if !packet.contains("DataMining") && !packet.contains("DigitalSourceType") {
        return;
    }
    let Some([mining, source]) = witness(packet) else { return };
    data.metadata.data_mining = mining;
    data.metadata.digital_source_type = source;
}

/// The packet is exclusively our own generated RDF, not retained source markup. The URI validator
/// accepts only safe ASCII identifier characters; the property names are constants.
pub(super) fn write(packet: String, meta: &Metadata) -> String {
    let mining = meta.data_mining.as_deref().and_then(|v| controlled_uri(0, v));
    let source = meta.digital_source_type.as_deref().and_then(|v| controlled_uri(1, v));
    let mut elements = String::new();
    if let Some(uri) = mining {
        elements.push_str(&format!("   <plus:DataMining rdf:resource=\"{uri}\"/>\n"));
    }
    if let Some(uri) = source {
        elements.push_str(&format!("   <Iptc4xmpExt:DigitalSourceType rdf:resource=\"{uri}\"/>\n"));
    }
    if elements.is_empty() {
        return packet;
    }
    // The stock writer already declares IPTC Extension; only PLUS is additional.
    let packet =
        if mining.is_some() { packet.replacen("<rdf:Description", &format!("<rdf:Description xmlns:plus=\"{PLUS_NS}\""), 1) } else { packet };
    packet.replacen("</rdf:Description>", &format!("{elements}</rdf:Description>"), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_xmp, write_xmp};

    const MINING: &str = "http://ns.useplus.org/ldf/vocab/DMI-PROHIBITED-AIMLTRAINING";
    const SOURCE: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/algorithmicMedia";

    #[test]
    fn controlled_uris_follow_bound_aliases_and_write_rdf_resources() {
        let packet = format!(
            "<r:RDF xmlns:r=\"{RDF_NS}\" xmlns:p=\"{PLUS_NS}\" xmlns:i=\"{IPTC_NS}\"><r:Description i:DigitalSourceType=\"{SOURCE}\"><p:DataMining r:resource=\"{MINING}\"/></r:Description></r:RDF>"
        );
        let data = parse_xmp(&packet).unwrap().metadata;
        assert_eq!(data.data_mining.as_deref(), Some(MINING));
        assert_eq!(data.digital_source_type.as_deref(), Some(SOURCE));
        let fresh = write_xmp(&data, Some("{}"));
        assert!(fresh.contains(&format!("xmlns:plus=\"{PLUS_NS}\"")));
        assert!(fresh.contains(&format!("<plus:DataMining rdf:resource=\"{MINING}\"/>")));
        assert!(fresh.contains(&format!("<Iptc4xmpExt:DigitalSourceType rdf:resource=\"{SOURCE}\"/>")));
        let again = parse_xmp(&fresh).unwrap();
        assert_eq!(again.metadata.data_mining.as_deref(), Some(MINING));
        assert_eq!(again.metadata.digital_source_type.as_deref(), Some(SOURCE));
        assert_eq!(again.lc_settings.as_deref(), Some("{}"));
    }

    #[test]
    fn controlled_uris_do_not_inherit_foreign_unbound_nested_or_ambiguous_values() {
        let wrapped = |decl: &str, body: &str| format!("<rdf:RDF xmlns:rdf=\"{RDF_NS}\" {decl}><rdf:Description>{body}</rdf:Description></rdf:RDF>");
        let plus = format!("xmlns:plus=\"{PLUS_NS}\"");
        let field = format!("<plus:DataMining rdf:resource=\"{MINING}\"/>");
        let cases = [
            wrapped("xmlns:plus=\"https://example.invalid/\"", &field),
            wrapped("", &field),
            wrapped(&plus, &format!("<wrapper>{field}</wrapper>")),
            wrapped(&plus, &format!("{field}{field}")),
            wrapped(&plus, &format!("<plus:DataMining><rdf:Bag><rdf:li>{MINING}</rdf:li></rdf:Bag></plus:DataMining>")),
            wrapped(&plus, &format!("<plus:DataMining rdf:resource=\"{MINING}\">other</plus:DataMining>")),
            wrapped(&plus, "<plus:DataMining rdf:resource=\"https://example.invalid/secret\"/>"),
            wrapped(&plus, &format!("<plus:DataMining rdf:resource=\"{MINING}?private=1\"/>")),
        ];
        for packet in cases {
            assert!(parse_xmp(&packet).unwrap().metadata.data_mining.is_none(), "{packet}");
        }
    }

    #[test]
    fn strict_values_cannot_be_substituted_by_tolerant_out_of_graph_or_default_namespace_properties() {
        let spoof = "http://ns.useplus.org/ldf/vocab/DMI-ALLOWED";
        let outside = format!(
            "<x:xmpmeta xmlns:x=\"{XMP_NS}\" xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\"><rdf:Description plus:DataMining=\"{spoof}\"/><rdf:RDF><rdf:Description plus:DataMining=\"{MINING}\"/></rdf:RDF></x:xmpmeta>"
        );
        assert_eq!(parse_xmp(&outside).unwrap().metadata.data_mining.as_deref(), Some(MINING));

        let default_attr = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\"><rdf:Description xmlns=\"{PLUS_NS}\" DataMining=\"{spoof}\"><plus:DataMining rdf:resource=\"{MINING}\"/></rdf:Description></rdf:RDF>"
        );
        assert_eq!(parse_xmp(&default_attr).unwrap().metadata.data_mining.as_deref(), Some(MINING));

        let nested = format!(
            "<root xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\"><rdf:Description plus:DataMining=\"{spoof}\"/><rdf:Description><rdf:RDF><rdf:Description plus:DataMining=\"{MINING}\"/></rdf:RDF></rdf:Description></root>"
        );
        assert!(parse_xmp(&nested).unwrap().metadata.data_mining.is_none());
    }

    #[test]
    fn truncated_tolerant_properties_do_not_supply_strict_controlled_authority() {
        // Exhaust the pinned tolerant parser's 1 MiB flattened-key budget with a bounded number of long
        // names following a spoof outside RDF. A later genuine property must not acquire the spoof's value.
        let long = "n".repeat(60_000);
        let spoof = "http://ns.useplus.org/ldf/vocab/DMI-ALLOWED";
        let filler = format!("<{long}>x</{long}>").repeat(18);
        let packet = format!(
            "<x:xmpmeta xmlns:x=\"{XMP_NS}\" xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\"><rdf:Description plus:DataMining=\"{spoof}\">{filler}</rdf:Description><rdf:RDF><rdf:Description plus:DataMining=\"{MINING}\"/></rdf:RDF></x:xmpmeta>"
        );
        let tolerant = super::super::parse_xmp_with(&packet, super::super::LC_NAMESPACES).unwrap();
        assert!(tolerant.properties_truncated);
        assert!(parse_xmp(&packet).unwrap().metadata.data_mining.is_none());
    }

    #[test]
    fn strict_scalar_resource_and_text_decode_xml_references() {
        let encoded = "http://ns.useplus.org/ldf/vocab/DMI-PROHIBITED-AIMLTRAININ&#71;";
        let encoded_source = "http://cv.iptc.org/newscodes/digitalsourcetype/algorithmicMedi&#97;";
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\" xmlns:i=\"{IPTC_NS}\"><rdf:Description><plus:DataMining rdf:resource=\"{encoded}\"/><i:DigitalSourceType>{encoded_source}</i:DigitalSourceType></rdf:Description></rdf:RDF>"
        );
        let m = parse_xmp(&packet).unwrap().metadata;
        assert_eq!(m.data_mining.as_deref(), Some(MINING));
        assert_eq!(m.digital_source_type.as_deref(), Some(SOURCE));
    }

    #[test]
    fn controlled_uris_preserve_future_vocabulary_codes_but_do_not_write_arbitrary_urls() {
        let future = "http://ns.useplus.org/ldf/vocab/DMI-FUTURE-EXTENSION";
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF_NS}\" xmlns:plus=\"{PLUS_NS}\"><rdf:Description><plus:DataMining>{future}</plus:DataMining></rdf:Description></rdf:RDF>"
        );
        let mut data = parse_xmp(&packet).unwrap().metadata;
        assert_eq!(data.data_mining.as_deref(), Some(future));
        assert!(data.digital_source_type.is_none());
        data.digital_source_type = Some("file:///private/place".into());
        let fresh = write_xmp(&data, None);
        assert!(fresh.contains(&format!("<plus:DataMining rdf:resource=\"{future}\"/>")));
        assert!(!fresh.contains("DigitalSourceType"));
        assert!(!fresh.contains("private/place"));
        assert!(parse_xmp(&write_xmp(&Metadata::default(), None)).unwrap().metadata.data_mining.is_none());
    }
}
