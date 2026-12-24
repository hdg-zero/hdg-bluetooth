//! Aucun décodeur ne doit paniquer, quels que soient les octets reçus par radio.

use hdg_bluetooth_proto::{Reader, att, avctp, avdtp, eir::Eir, mgmt, obex, sdp};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..600), connect: bool) {
        let _ = Eir::parse(&data);
        let _ = mgmt::parse(&data);
        let _ = mgmt::ControllerInfo::parse(&data);
        let _ = mgmt::parse_index_list(&data);
        let _ = sdp::parse_records(&data);
        let _ = sdp::parse_search_attribute_response(0, &data);
        let _ = sdp::serve(&[], 48, &data);
        let _ = avdtp::Assembler::default().push(&data);
        let _ = avdtp::Capabilities::parse(&data);
        let _ = avdtp::parse_endpoints(&data);
        let _ = avctp::Assembler::default().push(&data);
        let _ = att::parse_services(&data);
        let _ = att::parse_characteristics(&data);
        let _ = att::parse_info(&data);
        let _ = att::Server::new("PC", 0).handle(&data, att::DEFAULT_MTU);
        let _ = obex::Packet::parse(&data, connect);
    }

    /// Un type de message valide suivi de données quelconques atteint les décodeurs détaillés.
    #[test]
    fn mgmt_events_never_panic(code in 1u16..0x35, body in proptest::collection::vec(any::<u8>(), 0..320)) {
        let _ = mgmt::parse(&mgmt::command(code, 0, &body));
    }

    #[test]
    fn sdp_elements_round_trip(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        if let Ok(element) = sdp::Element::decode(&mut Reader::new(&data)) {
            let again = sdp::Element::decode(&mut Reader::new(&element.to_bytes()));
            prop_assert_eq!(again, Ok(element));
        }
    }

    #[test]
    fn file_names_stay_in_their_folder(name in ".{0,300}") {
        let safe = obex::safe_file_name(&name);
        prop_assert!(!safe.is_empty() && safe.len() <= 255);
        prop_assert!(!safe.contains(['/', '\\', '\0']) && !safe.starts_with('.'));
    }
}
