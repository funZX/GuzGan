//! Bounded reader and position hashing for Polyglot opening-book files.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;

use shakmaty::zobrist::Zobrist64;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Move, Position, Role, Square};

/// Maximum book size accepted by the reader (64 MiB).
pub const MAX_BOOK_BYTES: u64 = 64 * 1024 * 1024;
const RECORD_BYTES: usize = 16;

/// A decoded Polyglot book entry. `move_code` remains encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolyglotRecord {
    /// Polyglot position key.
    pub key: u64,
    /// Encoded Polyglot move.
    pub move_code: u16,
    /// Entry selection weight.
    pub weight: u16,
    /// Book learning value.
    pub learn: u32,
}

/// A Polyglot move decoded into its from/to squares and optional promotion.
///
/// Castling keeps Polyglot's king-to-rook-square destination; this matches
/// shakmaty's `Move::Castle::to()` and is resolved against legal moves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodedPolyglotMove {
    /// Origin square.
    pub from: Square,
    /// Destination square (the rook square for castling).
    pub to: Square,
    /// Promotion role, if present.
    pub promotion: Option<Role>,
}

/// Why a book position could not be looked up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolyglotLookupError {
    /// Standard Polyglot castling keys do not identify Chess960 castling
    /// rights unambiguously.
    UnsupportedChess960,
}

impl fmt::Display for PolyglotLookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedChess960 => {
                write!(f, "Polyglot book lookup does not support Chess960")
            }
        }
    }
}

impl std::error::Error for PolyglotLookupError {}

/// Errors while reading or validating a Polyglot book.
#[derive(Debug)]
pub enum PolyglotError {
    /// The book could not be opened or read.
    Io(io::Error),
    /// The input exceeds the configured byte limit.
    TooLarge { max_bytes: u64 },
    /// The input ends in a partial 16-byte record.
    Truncated { byte_len: usize },
}

impl fmt::Display for PolyglotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not read Polyglot book: {error}"),
            Self::TooLarge { max_bytes } => {
                write!(f, "Polyglot book exceeds the {max_bytes}-byte limit")
            }
            Self::Truncated { byte_len } => {
                write!(f, "Polyglot book has {byte_len} trailing bytes, not a full record")
            }
        }
    }
}

impl std::error::Error for PolyglotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::TooLarge { .. } | Self::Truncated { .. } => None,
        }
    }
}

/// A fully read and validated Polyglot book.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PolyglotBook {
    records: Vec<PolyglotRecord>,
}

impl PolyglotBook {
    /// Read and validate a book from a file, rejecting files larger than
    /// [`MAX_BOOK_BYTES`]. The bounded read also protects against a file
    /// growing after its metadata was checked.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, PolyglotError> {
        let file = File::open(path).map_err(PolyglotError::Io)?;
        let length = file.metadata().map_err(PolyglotError::Io)?.len();
        if length > MAX_BOOK_BYTES {
            return Err(PolyglotError::TooLarge {
                max_bytes: MAX_BOOK_BYTES,
            });
        }

        let bytes = read_bounded(file, MAX_BOOK_BYTES)?;
        Self::from_bytes(&bytes)
    }

    /// Parse and validate an in-memory book image under the same byte limit
    /// used by [`Self::load`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PolyglotError> {
        Self::from_bytes_with_limit(bytes, MAX_BOOK_BYTES)
    }

    /// Return all validated records in their on-disk key order.
    #[cfg(test)]
    pub fn records(&self) -> &[PolyglotRecord] {
        &self.records
    }

    /// Choose a weighted legal move for `position`, or `None` when no
    /// matching legal entry has positive weight.
    ///
    /// `castling_mode` is explicit because `Chess` does not retain the mode
    /// used when its FEN was parsed. `random_in_range` must return a value
    /// inside the supplied half-open range; this seam keeps callers free to
    /// supply an RNG and makes selection deterministic in tests.
    pub fn choose_move_with_rng(
        &self,
        position: &Chess,
        castling_mode: CastlingMode,
        mut random_in_range: impl FnMut(Range<u64>) -> u64,
    ) -> Result<Option<Move>, PolyglotLookupError> {
        if castling_mode == CastlingMode::Chess960 {
            return Err(PolyglotLookupError::UnsupportedChess960);
        }

        let candidates = self.legal_candidates(position);
        let total_weight = candidates
            .iter()
            .filter(|(_, weight)| *weight > 0)
            .map(|(_, weight)| u64::from(*weight))
            .sum::<u64>();
        if total_weight == 0 {
            return Ok(None);
        }

        let ticket = random_in_range(0..total_weight);
        if ticket >= total_weight {
            return Ok(None);
        }

        let mut cumulative_weight = 0;
        for (candidate, weight) in candidates {
            if weight == 0 {
                continue;
            }
            cumulative_weight += u64::from(weight);
            if ticket < cumulative_weight {
                return Ok(Some(candidate));
            }
        }

        // The range check and positive total above make this unreachable.
        Ok(None)
    }

    fn legal_candidates(&self, position: &Chess) -> Vec<(Move, u16)> {
        let key = position_hash(position);
        let first = self.records.partition_point(|record| record.key < key);
        let end = self.records.partition_point(|record| record.key <= key);
        let legal_moves: Vec<Move> = position.legal_moves().into_iter().collect();

        self.records[first..end]
            .iter()
            .filter_map(|record| {
                let decoded = decode_polyglot_move(record.move_code)?;
                legal_moves
                    .iter()
                    .copied()
                    .find(|candidate| {
                        candidate.from() == Some(decoded.from)
                            && candidate.to() == decoded.to
                            && candidate.promotion() == decoded.promotion
                    })
                    .map(|candidate| (candidate, record.weight))
            })
            .collect()
    }

    fn from_bytes_with_limit(bytes: &[u8], max_bytes: u64) -> Result<Self, PolyglotError> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(PolyglotError::TooLarge { max_bytes });
        }
        let (chunks, trailing_bytes) = bytes.as_chunks::<RECORD_BYTES>();
        if !trailing_bytes.is_empty() {
            return Err(PolyglotError::Truncated {
                byte_len: bytes.len(),
            });
        }

        let mut records = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let record = PolyglotRecord {
                key: u64::from_be_bytes(chunk[0..8].try_into().expect("fixed record field")),
                move_code: u16::from_be_bytes(chunk[8..10].try_into().expect("fixed record field")),
                weight: u16::from_be_bytes(chunk[10..12].try_into().expect("fixed record field")),
                learn: u32::from_be_bytes(chunk[12..16].try_into().expect("fixed record field")),
            };
            records.push(record);
        }
        records.sort_by_key(|record| record.key);

        Ok(Self { records })
    }
}

/// Decode a 16-bit Polyglot move. Invalid encodings and the reserved null
/// move are rejected.
pub fn decode_polyglot_move(move_code: u16) -> Option<DecodedPolyglotMove> {
    if move_code & 0x8000 != 0 {
        return None;
    }

    let to = Square::new((move_code & 0x3f) as u32);
    let from = Square::new(((move_code >> 6) & 0x3f) as u32);
    if from == to {
        return None;
    }

    let promotion = match (move_code >> 12) & 0x7 {
        0 => None,
        1 => Some(Role::Knight),
        2 => Some(Role::Bishop),
        3 => Some(Role::Rook),
        4 => Some(Role::Queen),
        _ => return None,
    };

    Some(DecodedPolyglotMove {
        from,
        to,
        promotion,
    })
}

/// Compute the Polyglot-compatible 64-bit Zobrist key for `position`.
///
/// Pseudo-legal en-passant rights are part of Polyglot's key convention.
pub fn position_hash(position: &Chess) -> u64 {
    position
        .zobrist_hash::<Zobrist64>(EnPassantMode::PseudoLegal)
        .0
}

fn read_bounded(mut reader: impl Read, max_bytes: u64) -> Result<Vec<u8>, PolyglotError> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(PolyglotError::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(PolyglotError::TooLarge { max_bytes });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;
    use std::process;
    use std::sync::atomic::{AtomicU64, Ordering};

    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    use super::*;

    static NEXT_BOOK_FILE_ID: AtomicU64 = AtomicU64::new(0);

    fn record_bytes(key: u64, move_code: u16, weight: u16, learn: u32) -> [u8; RECORD_BYTES] {
        let mut bytes = [0; RECORD_BYTES];
        bytes[0..8].copy_from_slice(&key.to_be_bytes());
        bytes[8..10].copy_from_slice(&move_code.to_be_bytes());
        bytes[10..12].copy_from_slice(&weight.to_be_bytes());
        bytes[12..16].copy_from_slice(&learn.to_be_bytes());
        bytes
    }

    fn encode_move(from: Square, to: Square, promotion: u16) -> u16 {
        ((promotion & 0x7) << 12) | ((from as u16) << 6) | (to as u16)
    }

    fn book_for(key: u64, entries: &[(u16, u16)]) -> PolyglotBook {
        let mut bytes = Vec::new();
        for &(move_code, weight) in entries {
            bytes.extend_from_slice(&record_bytes(key, move_code, weight, 0));
        }
        PolyglotBook::from_bytes(&bytes).expect("same-key records are sorted")
    }

    fn standard_position(fen: &str) -> Chess {
        fen.parse::<Fen>()
            .expect("test FEN parses")
            .into_position(CastlingMode::Standard)
            .expect("test position is valid")
    }

    #[test]
    fn position_hash_matches_polyglot_reference_vectors() {
        let start = Chess::default();
        assert_eq!(position_hash(&start), 0x463b_9618_1691_fc9c);

        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"
            .parse::<Fen>()
            .expect("reference FEN is valid")
            .into_position(CastlingMode::Standard)
            .expect("reference position is valid");
        assert_eq!(position_hash(&after_e4), 0x823c_9b50_fd11_4196);
    }

    #[test]
    fn hash_uses_the_pseudo_legal_en_passant_mode() {
        let position = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq e6 0 2"
            .parse::<Fen>()
            .expect("en-passant FEN is valid")
            .into_position(CastlingMode::Standard)
            .expect("en-passant position is valid");

        assert_eq!(
            position_hash(&position),
            position
                .zobrist_hash::<Zobrist64>(EnPassantMode::PseudoLegal)
                .0
        );
    }

    #[test]
    fn record_parser_reads_all_fields_in_big_endian_order() {
        let bytes = record_bytes(0x0123_4567_89ab_cdef, 0x1234, 0xabcd, 0x89ab_cdef);

        let book = PolyglotBook::from_bytes(&bytes).expect("one complete record is valid");

        assert_eq!(
            book.records(),
            &[PolyglotRecord {
                key: 0x0123_4567_89ab_cdef,
                move_code: 0x1234,
                weight: 0xabcd,
                learn: 0x89ab_cdef,
            }]
        );
    }

    #[test]
    fn parser_rejects_partial_records() {
        for byte_len in [15, 17] {
            let error = PolyglotBook::from_bytes(&vec![0; byte_len])
                .expect_err("partial records must be rejected");
            assert!(matches!(error, PolyglotError::Truncated { byte_len: len } if len == byte_len));
        }
    }

    #[test]
    fn parser_sorts_decreasing_keys_and_allows_duplicate_keys() {
        let mut unsorted = Vec::new();
        unsorted.extend_from_slice(&record_bytes(9, 0, 0, 0));
        unsorted.extend_from_slice(&record_bytes(8, 0, 0, 0));
        let sorted = PolyglotBook::from_bytes(&unsorted)
            .expect("valid records are sorted before lookup");
        assert_eq!(
            sorted.records().iter().map(|record| record.key).collect::<Vec<_>>(),
            [8, 9]
        );

        let mut duplicate = Vec::new();
        duplicate.extend_from_slice(&record_bytes(9, 1, 0, 0));
        duplicate.extend_from_slice(&record_bytes(9, 2, 0, 0));
        let duplicate = PolyglotBook::from_bytes(&duplicate)
            .expect("equal keys are valid entries");
        assert_eq!(duplicate.records().len(), 2);
    }

    #[test]
    fn loading_sorts_records_in_memory_without_rewriting_the_file() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&record_bytes(9, 0, 0, 0));
        bytes.extend_from_slice(&record_bytes(8, 0, 0, 0));
        let file_id = NEXT_BOOK_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "guzgan-polyglot-sort-{}-{file_id}.bin",
            process::id()
        ));
        fs::write(&path, &bytes).expect("test book is written");

        let book = PolyglotBook::load(&path).expect("unsorted book loads");

        assert_eq!(
            book.records().iter().map(|record| record.key).collect::<Vec<_>>(),
            [8, 9]
        );
        assert_eq!(
            fs::read(&path).expect("original book remains readable"),
            bytes,
            "in-memory sorting never rewrites the source book"
        );
        fs::remove_file(path).expect("test book is cleaned up");
    }

    #[test]
    fn bounded_loading_accepts_limit_and_rejects_one_byte_over() {
        assert_eq!(MAX_BOOK_BYTES, 64 * 1024 * 1024);
        assert!(read_bounded(Cursor::new([0; 16]), 16).is_ok());
        assert!(matches!(
            read_bounded(Cursor::new([0; 17]), 16),
            Err(PolyglotError::TooLarge { max_bytes: 16 })
        ));
        assert!(matches!(
            PolyglotBook::from_bytes_with_limit(&[0; 17], 16),
            Err(PolyglotError::TooLarge { max_bytes: 16 })
        ));
    }

    #[test]
    fn decoder_handles_regular_moves_promotions_and_invalid_codes() {
        let move_code = encode_move(Square::E2, Square::E4, 0);
        assert_eq!(
            decode_polyglot_move(move_code),
            Some(DecodedPolyglotMove {
                from: Square::E2,
                to: Square::E4,
                promotion: None,
            })
        );

        for (promotion, role) in [
            (1, Role::Knight),
            (2, Role::Bishop),
            (3, Role::Rook),
            (4, Role::Queen),
        ] {
            assert_eq!(
                decode_polyglot_move(encode_move(Square::E7, Square::E8, promotion)),
                Some(DecodedPolyglotMove {
                    from: Square::E7,
                    to: Square::E8,
                    promotion: Some(role),
                })
            );
        }
        assert!(decode_polyglot_move(encode_move(Square::E7, Square::E8, 5)).is_none());
        assert!(decode_polyglot_move(encode_move(Square::A1, Square::A1, 0)).is_none());
        assert!(decode_polyglot_move(0x8001).is_none());
    }

    #[test]
    fn lookup_matches_all_same_key_entries_and_selects_by_positive_weight() {
        let position = Chess::default();
        let key = position_hash(&position);
        let e2e4 = encode_move(Square::E2, Square::E4, 0);
        let d2d4 = encode_move(Square::D2, Square::D4, 0);
        let book = book_for(key, &[(e2e4, 2), (d2d4, 3)]);

        assert_eq!(
            book.choose_move_with_rng(&position, CastlingMode::Standard, |range| {
                assert_eq!(range, 0..5);
                0
            })
            .expect("standard chess lookup is supported")
            .and_then(|m| m.from().map(|from| (from, m.to()))),
            Some((Square::E2, Square::E4))
        );
        assert_eq!(
            book.choose_move_with_rng(&position, CastlingMode::Standard, |_| 2)
                .expect("standard chess lookup is supported")
                .and_then(|m| m.from().map(|from| (from, m.to()))),
            Some((Square::D2, Square::D4))
        );
    }

    #[test]
    fn lookup_excludes_zero_weight_and_illegal_decoded_entries() {
        let position = Chess::default();
        let key = position_hash(&position);
        let e2e4 = encode_move(Square::E2, Square::E4, 0);
        let illegal_e2e5 = encode_move(Square::E2, Square::E5, 0);
        let book = book_for(key, &[(e2e4, 0), (illegal_e2e5, u16::MAX)]);

        assert_eq!(
            book.choose_move_with_rng(&position, CastlingMode::Standard, |_| {
                panic!("no positive-weight legal candidate should request randomness")
            })
            .expect("standard chess lookup is supported"),
            None
        );

        let book = book_for(key, &[(e2e4, 0), (encode_move(Square::D2, Square::D4, 0), 1)]);
        assert_eq!(
            book.choose_move_with_rng(&position, CastlingMode::Standard, |_| 0)
                .expect("standard chess lookup is supported")
                .and_then(|m| m.from()),
            Some(Square::D2)
        );
    }

    #[test]
    fn lookup_decodes_promotions_and_standard_king_to_rook_castling() {
        let promotion_position =
            standard_position("7k/4P3/8/8/8/8/8/4K3 w - - 0 1");
        let promote_queen = encode_move(Square::E7, Square::E8, 4);
        let promotion_book = book_for(position_hash(&promotion_position), &[(promote_queen, 1)]);
        assert!(
            promotion_book
                .choose_move_with_rng(&promotion_position, CastlingMode::Standard, |_| 0)
                .expect("standard chess lookup is supported")
                .is_some_and(|m| m.promotion() == Some(Role::Queen))
        );

        let castle_position =
            standard_position("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        let castle_code = encode_move(Square::E1, Square::H1, 0);
        let castle_book = book_for(position_hash(&castle_position), &[(castle_code, 1)]);
        assert!(
            castle_book
                .choose_move_with_rng(&castle_position, CastlingMode::Standard, |_| 0)
                .expect("standard chess lookup is supported")
                .is_some_and(Move::is_castle)
        );
    }

    #[test]
    fn lookup_returns_none_for_empty_key_matches_and_zero_weight_entries() {
        let position = Chess::default();
        let unrelated_book = book_for(position_hash(&position).wrapping_add(1), &[(0x1234, 1)]);
        assert_eq!(
            unrelated_book
                .choose_move_with_rng(&position, CastlingMode::Standard, |_| 0)
                .expect("standard chess lookup is supported"),
            None
        );

        let no_weight_book = book_for(
            position_hash(&position),
            &[(encode_move(Square::E2, Square::E4, 0), 0)],
        );
        assert_eq!(
            no_weight_book
                .choose_move_with_rng(&position, CastlingMode::Standard, |_| 0)
                .expect("standard chess lookup is supported"),
            None
        );
    }

    #[test]
    fn chess960_lookup_is_explicitly_unsupported() {
        let position = "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1"
            .parse::<Fen>()
            .expect("Chess960 FEN parses")
            .into_position(CastlingMode::Chess960)
            .expect("Chess960 position is valid");

        assert_eq!(
            PolyglotBook::default().choose_move_with_rng(
                &position,
                CastlingMode::Chess960,
                |_| panic!("unsupported lookup must not request randomness"),
            ),
            Err(PolyglotLookupError::UnsupportedChess960)
        );
    }
}
