// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

use bytes2rgb::{pack_q5_cells_delta, unpack_q5_cells_delta};
use record_core::chunk::{encode_wva1_packet, EncodingFlag, WvaPacketHeaderSpec};
use record_core::commitment::{release_commitment_v2, revolution_commitment, sidecar_commitment};
use record_core::ecdc::{ecdc_codec_metadata_json, try_pack_ecdc_binary_config, EcdcCodecMetadata};
use record_core::gap::encode_cauchy_gap_payload;
use record_core::{
    encode_record_stream_metadata, PayloadDescriptor, PayloadEntryDescriptor, RecordStreamMetadata,
    SpiralFamily, TrackDescriptor, LEAD_OUT_REVISION, RECORD_STREAM_MAGIC,
    RECORD_STREAM_METADATA_VERSION,
};
use record_descriptor::{
    decode_record_descriptor_bytes, deferred_commitment, descriptor_commitment,
    encode_record_descriptor_with_fec, RecordDescriptor, ToneFieldDescriptor, TrackIsrc,
    PAYLOAD_ENCODING_TONED_V3, RECORD_DESCRIPTOR_VERSION,
};
use record_package::{encode_package, parse_package};
use record_sidecar::{
    build_package_display_header_bytes_from_json, build_sidecar_container_from_items_json,
    encode_sidecar_header_pointer, SidecarCarrier, SidecarHeaderPointer, SIDECAR_DEFAULT_SEED,
    SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn playable_example_recovers_the_published_flac() {
    let png = include_bytes!("../examples/records/two-notes.record.png");
    let flac = include_bytes!("../examples/records/two-notes.flac");
    let record = record_decode::decode_record_png(png).unwrap();
    assert_eq!(record.record_profile, "single45");
    assert_eq!(record.descriptor.base_pitch_q16, 176_121);
    assert_eq!(record.chunk_stream.bytes.len(), 24_002);

    let stream = record_core::parse_record_stream(&record.chunk_stream.bytes).unwrap();
    assert_eq!(stream.metadata.tracks[0].title, "Two notes");
    assert_eq!(
        stream.metadata.payload_descriptors[0].output_samples,
        Some(64_000)
    );
    assert_eq!(
        record_core::record_stream_payload_bytes(&stream),
        flac.as_slice()
    );
}

#[test]
fn compute_and_verify_spec_1_0_test_vectors() {
    // A.2: Canonical WVA1 stream (11-byte binary ECDC config + 1 FrameHeaderV2 packet)
    let ecdc_meta = EcdcCodecMetadata {
        model: "encodec_48khz".to_owned(),
        num_codebooks: 8,
        lm: true,
        fp_scale: 8192,
        min_range: 2,
        bitstream_version: 2,
        lm_frame_length: 203,
    };
    let ecdc_json = ecdc_codec_metadata_json(&ecdc_meta).unwrap();
    let ecdc_bin = try_pack_ecdc_binary_config(&ecdc_json).unwrap();

    let pkt_payload = [0x00u8, 0x00, 0x00, 0x04, 0xDE, 0xAD, 0xBE, 0xEF];
    let pkt = encode_wva1_packet(
        WvaPacketHeaderSpec {
            encoding: EncodingFlag::Opus,
            frame_count: 64_000,
            sample_rate: 48_000,
            channels: 2,
            pts: None,
            discontinuity: false,
            encrypted: false,
        },
        &pkt_payload,
    )
    .unwrap();

    let stream_meta = RecordStreamMetadata {
        version: RECORD_STREAM_METADATA_VERSION,
        encrypted: false,
        nte1: None,
        payload_descriptors: vec![PayloadDescriptor {
            container: "ECDC".to_owned(),
            codec: Some("ECDC".to_owned()),
            sample_rate: Some(48_000),
            channels: Some(2),
            block_samples: Some(64_960),
            output_offset_samples: Some(480),
            output_samples: Some(64_000),
            codec_metadata: Some(ecdc_json),
        }],
        payload_entries: vec![PayloadEntryDescriptor {
            byte_length: pkt_payload.len(),
            payload_descriptor_index: 0,
        }],
        tracks: vec![TrackDescriptor {
            title: "Side A".to_owned(),
            first_revolution_index: 0,
            revolution_count: 1,
        }],
        track_gaps: vec![],
    };
    let meta_bytes = encode_record_stream_metadata(&stream_meta).unwrap();
    let mut wva1 = Vec::new();
    wva1.extend_from_slice(RECORD_STREAM_MAGIC);
    wva1.extend_from_slice(&(meta_bytes.len() as u32).to_be_bytes());
    wva1.extend_from_slice(&meta_bytes);
    wva1.extend_from_slice(&pkt);
    let decoded_meta = record_core::record_stream_metadata(&wva1).unwrap();
    assert_eq!(decoded_meta.payload_entries, stream_meta.payload_entries);
    assert_eq!(decoded_meta.tracks, stream_meta.tracks);

    // A.2: Canonical WVS1 sidecar + WVD1 32-byte binary display header + 48-byte pointer
    let wvd1 = build_package_display_header_bytes_from_json("{}").unwrap();
    let wvs1 = build_sidecar_container_from_items_json(
        r#"[{"type":"utf8Text","codec":"raw","name":"note.txt","text":"Wavey 1.0"}]"#,
    )
    .unwrap();
    assert!(record_sidecar::validate_sidecar_container(&wvs1).is_ok());

    // A.3: Canonical WVR1 v1 rim descriptor (16-byte RS FEC parity)
    let release_id = [
        0x01, 0x93, 0xBA, 0xC0, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05,
        0x06,
    ];
    let desc = RecordDescriptor {
        version: RECORD_DESCRIPTOR_VERSION,
        checksum_protected: true,
        b_value_bits: 0.25f64.to_bits(),
        base_pitch_q16: 102_944,
        cut_inner_radius: 278,
        silent_groove_b_value_bits: 0,
        silent_pitch_q16: 131_072,
        fec_parity_len: 16,
        spiral_family: SpiralFamily::Archimedean,
        spiral_clockwise: false,
        record_profile: "single45".to_owned(),
        stream_byte_length: wva1.len(),
        payload_encoding: PAYLOAD_ENCODING_TONED_V3.to_owned(),
        title: Some("Westside".to_owned()),
        artist: Some("Lori Asha".to_owned()),
        release_id: Some(release_id),
        catalog_number: None,
        label: None,
        artwork_credit: None,
        canonical_url: None,
        license: None,
        created_at: None,
        copyright_year: None,
        copyright_holder: None,
        signed_release_reference: None,
        bsc_pointer: None,
        tone_field: Some(ToneFieldDescriptor {
            grid_size: 1,
            bits_per_pixel: 20,
            feedback_q8: 168,
            gap_lightness_q8: 0,
            raw_8bit_cells: true,
            cells: vec![[255, 192, 203]],
            gap_switch_offsets: vec![],
        }),
        seek_points: vec![],
        waveform_overview: None,
        encryption_params: None,
        cache_encryption: None,
        chain_anchor: None,
        additional_signatures: vec![],
        isrcs: vec![],
        upc: None,
        deferred_attestation: None,
        lead_out_geometry_revision: LEAD_OUT_REVISION,
        run_out_tone: None,
        silent_groove: None,
        playback_speed: None,
        playback_rpm_centi: None,
        side_topology: None,
        centre_hole: None,
        matrix_number: None,
        composition_copyright: None,
        track_credits: vec![],
        press_isrcs: vec![],
        press_upc: None,
        release_date: None,
        iswcs: vec![],
        content_advisory: None,
        genre: None,
        language: None,
    };
    let wvr1 = encode_record_descriptor_with_fec(&desc, 16).unwrap();
    let decoded_desc = decode_record_descriptor_bytes(&wvr1).unwrap();
    assert_eq!(decoded_desc.title.as_deref(), Some("Westside"));
    let core_commit = descriptor_commitment(&desc).unwrap();

    // A.4: WVP1 package (without sidecar, so WVP1 computes exact SHA-256 of WVR1 & WVA1!)
    let wvp1 = encode_package(&wvr1, &wva1, None).unwrap();
    let parsed_pkg = parse_package(&wvp1).unwrap();
    let wvr1_sha = parsed_pkg.sections[0].sha256;
    let wva1_sha = parsed_pkg.sections[1].sha256;

    let rev0 = revolution_commitment(release_id, 0, [0x11u8; 32]);
    let press_commit = release_commitment_v2(release_id, 0, 1, wva1_sha, core_commit, &[rev0]);
    let mut registered = decoded_desc;
    registered.isrcs.push(TrackIsrc {
        track_index: 0,
        code: "USRC17607839".to_owned(),
    });
    let def_commit = deferred_commitment(&registered).unwrap();
    let sc_commit = sidecar_commitment(press_commit, [0x22u8; 32]);

    let ptr = encode_sidecar_header_pointer(&SidecarHeaderPointer {
        scheme: SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2.to_owned(),
        carriers: vec![
            SidecarCarrier::LeadIn,
            SidecarCarrier::SilentGroove,
            SidecarCarrier::Trailer,
            SidecarCarrier::Intergroove,
            SidecarCarrier::Label,
        ],
        fec_parity_len: 32,
        seed: SIDECAR_DEFAULT_SEED,
        length: wvs1.len(),
        sha256: "22".repeat(32),
        sha256_bytes: [0x22u8; 32],
    })
    .unwrap();

    // A.5: WVG1 Cauchy FEC gap ring over 2 packets
    let wvg1 = encode_cauchy_gap_payload(
        48_000,
        28 + 8,
        0x1234_5678,
        0,
        &[&[1, 2, 3, 4], &[5, 6, 7, 8]],
    )
    .unwrap();

    // A.6: 2x2 ToneField planar Clamped-Gradient + prefix-tree coding
    let cells_2x2 = [[24, 32, 48], [24, 32, 48], [24, 40, 48], [24, 40, 56]];
    let packed_q5 = pack_q5_cells_delta(2, &cells_2x2).unwrap();
    let unpacked_q5 = unpack_q5_cells_delta(2, &packed_q5).unwrap();
    assert_eq!(unpacked_q5.len(), 4);

    assert_eq!(hex(&ecdc_bin), "ecdc01030208804002cb01");
    assert_eq!(
        hex(&pkt),
        "ae1826080008fa007640bf2f00000004deadbeef"
    );
    assert_eq!(
        hex(&wva1),
        "575641310000002f010001042e0000bb80020000fdc0000001e00000fa000becdc01030208804002cb0100010800010006536964652041ae1826080008fa007640bf2f00000004deadbeef"
    );
    assert_eq!(
        hex(&wvr1),
        "5756523101100001003b00000000004b00019220011600100002000073beb6db0111010193bac000007000800001020304050602150003085765737473696465094c6f72692041736861040b0114a800010103ffc0cb005434ec24363c0d1ce63a6ef19e7d5e53cd521adc"
    );
    assert_eq!(
        hex(&wvr1_sha),
        "797e4d3a8f2dc7018dc111d8af806b393e41a3a1e4788c7eb1372ba7da54f6ce"
    );
    assert_eq!(
        hex(&wva1_sha),
        "8acc881f5daf6a7473d69f28c391d93215aaba039a6eca74c5d390f9ed9e3889"
    );
    assert_eq!(
        hex(&core_commit),
        "307c02dda45e5b44e9b3c9e1ed5c1b903354f51e5b3dfa981eee40ab0f0969c2"
    );
    assert_eq!(
        hex(&rev0),
        "4c3484939b4d7723c4567d44781832d7b888982b086f63669e773a4a5f955e61"
    );
    assert_eq!(
        hex(&press_commit),
        "149446d9f455df7bdc03f7db9f35049e4a0bc053d504b5fd6f3c88da71fb567f"
    );
    assert_eq!(
        hex(&def_commit),
        "ba71a9a3b223ae1c604c09a0f8fb589fce6782c759dab41da7b81c6f8077b5e3"
    );
    assert_eq!(
        hex(&sc_commit),
        "9b02ce9ed610ae4358121aad41eeb101617706415499e458e6b4140423eb3751"
    );
    assert_eq!(
        hex(&wvd1),
        "575644310100004000ff07d0051403488000800003e80000ff0000001db57233"
    );
    assert_eq!(
        hex(&wvs1),
        "575653310100000100000045010000000000000900000009000800186e6f74652e747874746578742f706c61696e3b636861727365743d7574662d38576176657920312e30"
    );
    assert_eq!(
        hex(&ptr),
        "5756533101013b104b504752000000452222222222222222222222222222222222222222222222222222222222222222"
    );
    assert_eq!(
        hex(&wvg1),
        "5756473101010000000000000000bb800000000000000024020200048d0379f178f68cf3"
    );
    assert_eq!(
        hex(&wvp1[..128]),
        "575650310100000200000080000000000000013654bd5fd0010000000000000000000080000000000000006b797e4d3a8f2dc7018dc111d8af806b393e41a3a1e4788c7eb1372ba7da54f6ce0200000000000000000000eb000000000000004b8acc881f5daf6a7473d69f28c391d93215aaba039a6eca74c5d390f9ed9e3889"
    );
    assert_eq!(hex(&packed_q5), "f520fa0a791028");
}
