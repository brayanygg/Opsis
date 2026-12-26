use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Num { value: u128, raw_len: usize },
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImageName {
    /// -1: cover/portada, 0: normal, 1: extra/bonus/epilogue/back
    pub special_rank: i8,
    pub prefix_keyword: Option<String>,
    pub primary_number: Option<u64>,
    pub sub_number: Option<u64>,
    pub sub_suffix: Option<char>,
    pub trailing_label: String,
    pub tokens: Vec<Token>,
    pub natural_sort_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFolderSequence {
    pub display_base: String,
    pub normalized_base: String,
    pub index_value: Option<u64>,
    pub index_end_value: Option<u64>,
    pub index_suffix: Option<char>,
    pub chapters: Vec<u64>,
    pub is_grouped_candidate: bool,
}

/// Folds common Latin diacritics to ASCII and lowercases the string.
pub fn fold_ascii_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let lower = match ch {
            'Á' | 'À' | 'Ä' | 'Â' | 'Ã' | 'Å' | 'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'É' | 'È' | 'Ë' | 'Ê' | 'é' | 'è' | 'ë' | 'ê' => 'e',
            'Í' | 'Ì' | 'Ï' | 'Î' | 'í' | 'ì' | 'ï' | 'î' => 'i',
            'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' | 'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'Ú' | 'Ù' | 'Ü' | 'Û' | 'ú' | 'ù' | 'ü' | 'û' => 'u',
            'Ñ' | 'ñ' => 'n',
            'Ç' | 'ç' => 'c',
            c => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
                continue;
            }
        };
        out.push(lower);
    }
    out
}

/// Strips the file extension from a filename (only if a non-empty stem remains).
pub fn file_stem_str(file_name: &str) -> &str {
    match file_name.rsplit_once('.') {
        Some((stem, _ext)) if !stem.is_empty() => stem,
        _ => file_name,
    }
}

/// Tokenizes a folded string into alternating `Text` and `Num` segments.
pub fn tokenize(input: &str) -> Vec<Token> {
    let folded = fold_ascii_lower(input);
    let mut tokens = Vec::new();
    let mut cur_text = String::new();
    let mut cur_num = String::new();

    for ch in folded.chars() {
        if ch.is_ascii_digit() {
            if !cur_text.is_empty() {
                tokens.push(Token::Text(std::mem::take(&mut cur_text)));
            }
            cur_num.push(ch);
        } else {
            if !cur_num.is_empty() {
                let raw_len = cur_num.len();
                let value = cur_num.parse::<u128>().unwrap_or(u128::MAX);
                tokens.push(Token::Num { value, raw_len });
                cur_num.clear();
            }
            cur_text.push(ch);
        }
    }

    if !cur_text.is_empty() {
        tokens.push(Token::Text(cur_text));
    }
    if !cur_num.is_empty() {
        let raw_len = cur_num.len();
        let value = cur_num.parse::<u128>().unwrap_or(u128::MAX);
        tokens.push(Token::Num { value, raw_len });
    }

    tokens
}

/// Parses a Roman numeral conservatively (only valid standard symbols I..C / values 1..=399).
pub fn parse_roman_numeral(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 10 {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if !lower
        .chars()
        .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c'))
    {
        return None;
    }
    let val = |c: char| -> u64 {
        match c {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => 0,
        }
    };
    let chars: Vec<char> = lower.chars().collect();
    let mut total = 0u64;
    let mut i = 0;
    while i < chars.len() {
        let cur = val(chars[i]);
        let next = if i + 1 < chars.len() {
            val(chars[i + 1])
        } else {
            0
        };
        if cur < next {
            // Only standard subtractive pairs allowed (IV, IX, XL, XC)
            if !matches!((cur, next), (1, 5) | (1, 10) | (10, 50) | (10, 100)) {
                return None;
            }
            total += next - cur;
            i += 2;
        } else {
            total += cur;
            i += 1;
        }
    }
    // Validate canonical round-trip so bogus strings like "iiix" or "vv" are rejected.
    if to_roman_canonical(total).as_deref() == Some(lower.as_str()) {
        Some(total)
    } else {
        None
    }
}

fn to_roman_canonical(mut n: u64) -> Option<String> {
    if n == 0 || n > 399 {
        return None;
    }
    const TABLE: &[(u64, &str)] = &[
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut s = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            s.push_str(sym);
            n -= v;
        }
    }
    Some(s)
}

fn is_separator(ch: char) -> bool {
    matches!(ch, ' ' | '_' | '-' | '.' | ',' | '(' | ')' | '[' | ']' | ':' | ';' | '#')
}

fn is_sequence_keyword(word: &str) -> bool {
    matches!(
        word,
        "capitulo"
            | "cap"
            | "chapter"
            | "ch"
            | "episodio"
            | "ep"
            | "parte"
            | "part"
            | "volumen"
            | "vol"
            | "tomo"
            | "pagina"
            | "pag"
            | "page"
            | "pg"
            | "p"
            | "num"
            | "no"
            | "nro"
    )
}

fn is_folder_sequence_keyword(word: &str) -> bool {
    matches!(
        word,
        "capitulo"
            | "cap"
            | "chapter"
            | "ch"
            | "episodio"
            | "ep"
            | "parte"
            | "part"
            | "volumen"
            | "vol"
            | "tomo"
            | "temporada"
            | "season"
            | "libro"
            | "book"
            | "t"
            | "v"
    )
}

fn detect_special_rank(stem_folded: &str) -> i8 {
    let words: Vec<&str> = stem_folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words
        .iter()
        .any(|w| matches!(*w, "cover" | "portada" | "front" | "frontcover" | "caratula"))
    {
        return -1;
    }
    if words.iter().any(|w| {
        matches!(
            *w,
            "extra" | "extras" | "bonus" | "omake" | "epilogo" | "epilogue" | "contraportada" | "backcover"
        )
    }) {
        return 1;
    }
    0
}

/// Scans `folded` for a sequence keyword with strict word-boundary enforcement
/// followed by optional separator(s) and either digits or a Roman numeral.
///
/// This prevents false positives such as matching `p` inside `playa` or `photo`.
fn extract_keyword_sequence(
    folded: &str,
) -> Option<(String, u64, Option<u64>, Option<char>, String)> {
    let bytes = folded.as_bytes();
    let chars: Vec<(usize, char)> = folded.char_indices().collect();

    for (ci, &(byte_pos, ch)) in chars.iter().enumerate() {
        if !ch.is_ascii_alphabetic() {
            continue;
        }
        // Require word boundary BEFORE keyword (start of string or non-alphanumeric).
        if ci > 0 && chars[ci - 1].1.is_alphanumeric() {
            continue;
        }

        // Collect contiguous alphabetic run.
        let mut end_ci = ci;
        while end_ci < chars.len() && chars[end_ci].1.is_ascii_alphabetic() {
            end_ci += 1;
        }
        let end_byte = if end_ci < chars.len() {
            chars[end_ci].0
        } else {
            bytes.len()
        };
        let word = &folded[byte_pos..end_byte];
        if !is_sequence_keyword(word) {
            continue;
        }

        // Skip optional separators immediately after the keyword.
        let mut cur = end_ci;
        while cur < chars.len() && is_separator(chars[cur].1) {
            cur += 1;
        }
        if cur >= chars.len() {
            continue;
        }

        // Try arabic digits (with optional decimal `.sub` and optional single-letter suffix `a`/`b`).
        if chars[cur].1.is_ascii_digit() {
            let num_start = chars[cur].0;
            while cur < chars.len() && chars[cur].1.is_ascii_digit() {
                cur += 1;
            }
            let num_end = if cur < chars.len() {
                chars[cur].0
            } else {
                bytes.len()
            };
            let Ok(primary) = folded[num_start..num_end].parse::<u64>() else {
                continue;
            };

            let (sub_num, sub_suffix, after_idx) = parse_sub_and_suffix(folded, &chars, cur);
            let tail_start = if after_idx < chars.len() {
                chars[after_idx].0
            } else {
                bytes.len()
            };
            let trailing = folded[tail_start..].trim_matches(is_separator).to_string();
            return Some((word.to_string(), primary, sub_num, sub_suffix, trailing));
        }

        // Try Roman numeral ONLY if separated from keyword by at least one separator
        // (avoids matching `cap` + `i` inside `capitulo` or `capi`).
        if cur > end_ci && chars[cur].1.is_ascii_alphabetic() {
            let rom_start = chars[cur].0;
            let mut r_end = cur;
            while r_end < chars.len() && chars[r_end].1.is_ascii_alphabetic() {
                r_end += 1;
            }
            // Require boundary after Roman numeral.
            let rom_end_byte = if r_end < chars.len() {
                chars[r_end].0
            } else {
                bytes.len()
            };
            if let Some(val) = parse_roman_numeral(&folded[rom_start..rom_end_byte]) {
                let trailing = folded[rom_end_byte..].trim_matches(is_separator).to_string();
                return Some((word.to_string(), val, None, None, trailing));
            }
        }
    }

    None
}

fn parse_sub_and_suffix(
    folded: &str,
    chars: &[(usize, char)],
    mut cur: usize,
) -> (Option<u64>, Option<char>, usize) {
    let bytes_len = folded.len();
    let mut sub_num = None;
    let mut sub_suffix = None;

    // Optional decimal sub-number like `10.5`
    if cur + 1 < chars.len() && chars[cur].1 == '.' && chars[cur + 1].1.is_ascii_digit() {
        let sub_start = chars[cur + 1].0;
        let mut s_end = cur + 1;
        while s_end < chars.len() && chars[s_end].1.is_ascii_digit() {
            s_end += 1;
        }
        let sub_end_byte = if s_end < chars.len() {
            chars[s_end].0
        } else {
            bytes_len
        };
        if let Ok(sn) = folded[sub_start..sub_end_byte].parse::<u64>() {
            sub_num = Some(sn);
            cur = s_end;
        }
    }

    // Optional single-letter suffix like `01a`, `01b` (only if followed by end or separator,
    // so `Capitulo1Amarillo` keeps `amarillo` as trailing_label rather than suffix `'a'`).
    if cur < chars.len() && chars[cur].1.is_ascii_alphabetic() {
        let next_is_boundary = cur + 1 == chars.len() || is_separator(chars[cur + 1].1);
        if next_is_boundary {
            sub_suffix = Some(chars[cur].1);
            cur += 1;
        }
    }

    (sub_num, sub_suffix, cur)
}

/// Fallback extraction when no sequence keyword is present: finds the last numeric group
/// (e.g. `01`, `1`, `01a`, `img_004`, `page-12.5`) and preserves trailing text if ambiguous.
fn extract_plain_number(folded: &str) -> Option<(u64, Option<u64>, Option<char>, String)> {
    let chars: Vec<(usize, char)> = folded.char_indices().collect();
    let bytes_len = folded.len();

    let mut i = 0;
    let mut last_match = None;
    while i < chars.len() {
        if chars[i].1.is_ascii_digit() {
            let start = chars[i].0;
            let mut end = i;
            while end < chars.len() && chars[end].1.is_ascii_digit() {
                end += 1;
            }
            let end_byte = if end < chars.len() {
                chars[end].0
            } else {
                bytes_len
            };
            if let Ok(num) = folded[start..end_byte].parse::<u64>() {
                let (sub_num, sub_suffix, after_idx) = parse_sub_and_suffix(folded, &chars, end);
                let tail_start = if after_idx < chars.len() {
                    chars[after_idx].0
                } else {
                    bytes_len
                };
                let trailing = folded[tail_start..].trim_matches(is_separator).to_string();
                last_match = Some((num, sub_num, sub_suffix, trailing));
                i = after_idx;
                continue;
            }
        }
        i += 1;
    }

    last_match
}

/// Builds a lexicographically sortable natural key string for SQLite inspection/debugging.
pub fn build_natural_sort_key(
    special_rank: i8,
    primary_number: Option<u64>,
    sub_number: Option<u64>,
    sub_suffix: Option<char>,
    tokens: &[Token],
) -> String {
    let rank_char = match special_rank {
        -1 => '0',
        0 => '1',
        _ => '2',
    };
    let mut key = String::with_capacity(64);
    key.push(rank_char);
    key.push('|');

    if let Some(n) = primary_number {
        key.push('n');
        key.push_str(&format!("{:012}", n));
        key.push('.');
        key.push_str(&format!("{:06}", sub_number.unwrap_or(0)));
        key.push(sub_suffix.unwrap_or(' '));
        key.push('|');
    } else {
        key.push_str("u|");
    }

    for tok in tokens {
        match tok {
            Token::Num { value, .. } => key.push_str(&format!("{:012}", value.min(&999_999_999_999))),
            Token::Text(t) => key.push_str(t),
        }
    }
    key
}

/// Parses an image filename into its structured sort and confidence metadata.
pub fn parse_image_name(file_name: &str) -> ParsedImageName {
    let stem = file_stem_str(file_name);
    let folded = fold_ascii_lower(stem);
    let tokens = tokenize(stem);
    let special_rank = detect_special_rank(&folded);

    let (prefix_keyword, primary_number, sub_number, sub_suffix, trailing_label) =
        if let Some((kw, num, sub, suf, trail)) = extract_keyword_sequence(&folded) {
            (Some(kw), Some(num), sub, suf, trail)
        } else if let Some((num, sub, suf, trail)) = extract_plain_number(&folded) {
            (None, Some(num), sub, suf, trail)
        } else {
            (None, None, None, None, folded.clone())
        };

    let natural_sort_key =
        build_natural_sort_key(special_rank, primary_number, sub_number, sub_suffix, &tokens);

    ParsedImageName {
        special_rank,
        prefix_keyword,
        primary_number,
        sub_number,
        sub_suffix,
        trailing_label,
        tokens,
        natural_sort_key,
    }
}

/// Compares two parsed filenames in natural sequence order.
pub fn compare_parsed_names(a: &ParsedImageName, b: &ParsedImageName) -> Ordering {
    a.special_rank
        .cmp(&b.special_rank)
        .then_with(|| match (a.primary_number, b.primary_number) {
            (Some(na), Some(nb)) => na
                .cmp(&nb)
                .then_with(|| a.sub_number.unwrap_or(0).cmp(&b.sub_number.unwrap_or(0)))
                .then_with(|| a.sub_suffix.cmp(&b.sub_suffix)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
        .then_with(|| compare_tokens(&a.tokens, &b.tokens))
}

fn compare_tokens(a: &[Token], b: &[Token]) -> Ordering {
    for (ta, tb) in a.iter().zip(b.iter()) {
        let ord = match (ta, tb) {
            (Token::Num { value: va, .. }, Token::Num { value: vb, .. }) => va.cmp(vb),
            (Token::Text(xa), Token::Text(xb)) => xa.cmp(xb),
            (Token::Num { .. }, Token::Text(_)) => Ordering::Less,
            (Token::Text(_), Token::Num { .. }) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// Sorts a slice of filenames using `parse_image_name` and calculates a
/// sequence confidence score in `[0.0, 1.0]`:
///
/// - **High (>= 0.80):** consistent numeric sequence with no primary-number ties.
/// - **Medium (0.50–0.79):** gaps, mixed prefixes, or a minority of unnumbered files.
/// - **Low (< 0.50):** ambiguous ties (e.g. `Capitulo1Amarillo` vs `Capitulo1Azul`)
///   or mostly unnumbered names.
pub fn sort_and_score_names(file_names: &[String]) -> (Vec<(usize, ParsedImageName)>, f64) {
    if file_names.is_empty() {
        return (Vec::new(), 1.0);
    }

    let mut parsed: Vec<(usize, ParsedImageName)> = file_names
        .iter()
        .enumerate()
        .map(|(idx, name)| (idx, parse_image_name(name)))
        .collect();

    parsed.sort_by(|(ia, pa), (ib, pb)| {
        compare_parsed_names(pa, pb).then_with(|| file_names[*ia].cmp(&file_names[*ib]))
    });

    if parsed.len() == 1 {
        let score = if parsed[0].1.primary_number.is_some() || parsed[0].1.special_rank != 0 {
            1.0
        } else {
            0.75
        };
        return (parsed, score);
    }

    // Score only non-special items for sequence regularity.
    let regular: Vec<&ParsedImageName> = parsed
        .iter()
        .map(|(_, p)| p)
        .filter(|p| p.special_rank == 0)
        .collect();

    if regular.is_empty() {
        return (parsed, 0.8);
    }

    let numbered: Vec<&ParsedImageName> = regular
        .iter()
        .copied()
        .filter(|p| p.primary_number.is_some())
        .collect();

    let numbered_ratio = numbered.len() as f64 / regular.len() as f64;
    if numbered.is_empty() {
        return (parsed, 0.2);
    }

    let mut score = 0.35 + 0.65 * numbered_ratio;

    // Detect ties on (primary_number, sub_number, sub_suffix).
    let mut seen_keys = HashSet::new();
    let mut ties = 0usize;
    for p in &numbered {
        let key = (p.primary_number.unwrap(), p.sub_number, p.sub_suffix);
        if !seen_keys.insert(key) {
            ties += 1;
        }
    }
    if ties > 0 {
        let tie_ratio = ties as f64 / numbered.len() as f64;
        score -= (0.45 * tie_ratio).max(0.30);
    }

    // Penalize mixed explicit prefixes (e.g., half `cap`, half `pag`).
    let prefixes: HashSet<&str> = numbered
        .iter()
        .filter_map(|p| p.prefix_keyword.as_deref())
        .collect();
    if prefixes.len() > 1 {
        score -= 0.15;
    }

    // Penalize large gaps in numeric sequence.
    let mut unique_nums: Vec<u64> = numbered
        .iter()
        .filter_map(|p| p.primary_number)
        .collect();
    unique_nums.sort_unstable();
    unique_nums.dedup();
    if unique_nums.len() >= 2 {
        let span = unique_nums.last().unwrap() - unique_nums.first().unwrap() + 1;
        let density = unique_nums.len() as f64 / span as f64;
        if density < 0.5 {
            score -= 0.20;
        } else if density < 0.85 {
            score -= 0.08;
        }
    }

    let clamped = (score.clamp(0.0, 1.0) * 100.0).round() / 100.0;
    (parsed, clamped)
}

/// Normalizes a folder text segment into lowercase, accent-folded, space-separated words.
fn normalize_skeleton_part(raw: &str) -> String {
    let folded = fold_ascii_lower(raw);
    let mut out = String::with_capacity(folded.len());
    let mut last_was_space = true;
    for ch in folded.chars() {
        if is_separator(ch) || ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    out.trim().to_string()
}

#[derive(Debug, Clone)]
struct FolderChapterBlock {
    start_byte: usize,
    end_byte: usize,
    chapters: Vec<u64>,
    sub_suffix: Option<char>,
    is_multi: bool,
}

/// Checks if `rest` begins with a chapter connector (`y`, `e`, `&`, `,`, `-`, `al`, `a`)
/// followed by optional spaces and a digit, returning `(connector_len_bytes, is_range)`.
fn match_chapter_connector(rest: &str) -> Option<(usize, bool)> {
    let folded_chars: Vec<(usize, char)> = rest.char_indices().collect();
    if folded_chars.is_empty() {
        return None;
    }

    let mut ci = 0;
    while ci < folded_chars.len() && folded_chars[ci].1.is_whitespace() {
        ci += 1;
    }
    if ci >= folded_chars.len() {
        return None;
    }

    let is_range;
    let first_ch = folded_chars[ci].1;
    if matches!(first_ch, '&' | ',' | '-') {
        is_range = first_ch == '-';
        ci += 1;
    } else if first_ch.is_ascii_alphabetic() {
        let word_start = folded_chars[ci].0;
        let mut w_end = ci;
        while w_end < folded_chars.len() && folded_chars[w_end].1.is_ascii_alphabetic() {
            w_end += 1;
        }
        let word_end_byte = if w_end < folded_chars.len() {
            folded_chars[w_end].0
        } else {
            rest.len()
        };
        let word_lower = fold_ascii_lower(&rest[word_start..word_end_byte]);
        if !matches!(word_lower.as_str(), "y" | "e" | "al" | "a") {
            return None;
        }
        // Require whitespace before alphabetic connectors to avoid splitting words like "1a".
        if ci == 0 || !folded_chars[ci - 1].1.is_whitespace() {
            return None;
        }
        is_range = matches!(word_lower.as_str(), "al" | "a");
        ci = w_end;
        // Require whitespace after alphabetic connectors before next number.
        if ci >= folded_chars.len() || !folded_chars[ci].1.is_whitespace() {
            return None;
        }
    } else {
        return None;
    }

    while ci < folded_chars.len() && folded_chars[ci].1.is_whitespace() {
        ci += 1;
    }
    if ci < folded_chars.len() && folded_chars[ci].1.is_ascii_digit() {
        Some((folded_chars[ci].0, is_range))
    } else {
        None
    }
}

/// Scans `trimmed` for numeric tokens and multi-chapter conjunction/range blocks
/// (e.g., `1`, `02`, `1 y 2`, `1-2`, `1 & 2`, `01, 02`, `01 al 02`).
fn find_folder_chapter_blocks(trimmed: &str) -> Vec<FolderChapterBlock> {
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let len = trimmed.len();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        if !chars[i].1.is_ascii_digit() {
            i += 1;
            continue;
        }

        // Skip numbers glued inside an alphabetic word (e.g. `mp4` or `h264`),
        // unless it's a glued trailing suffix handled later.
        let prev_is_alpha = i > 0 && chars[i - 1].1.is_alphabetic();
        if prev_is_alpha {
            // Still advance past the digit run.
            while i < chars.len() && chars[i].1.is_ascii_digit() {
                i += 1;
            }
            continue;
        }

        let block_start = chars[i].0;
        let mut cur = i;
        let mut chapters = Vec::new();
        let mut is_multi = false;
        let mut sub_suffix = None;
        let mut block_end = block_start;
        let mut valid_block = true;

        loop {
            let num_start = chars[cur].0;
            while cur < chars.len() && chars[cur].1.is_ascii_digit() {
                cur += 1;
            }
            let num_end = if cur < chars.len() {
                chars[cur].0
            } else {
                len
            };
            let Ok(num) = trimmed[num_start..num_end].parse::<u64>() else {
                valid_block = false;
                break;
            };

            // Skip optional decimal fraction like `3.5` (keep `3` as integer chapter key).
            if cur + 1 < chars.len()
                && chars[cur].1 == '.'
                && chars[cur + 1].1.is_ascii_digit()
            {
                cur += 1;
                while cur < chars.len() && chars[cur].1.is_ascii_digit() {
                    cur += 1;
                }
            }

            // Optional single-letter suffix (e.g. `2a`, `2b`) if followed by boundary.
            if cur < chars.len() && chars[cur].1.is_ascii_alphabetic() {
                let next_is_boundary =
                    cur + 1 == chars.len() || is_separator(chars[cur + 1].1);
                if next_is_boundary {
                    if chapters.is_empty() {
                        sub_suffix = Some(chars[cur].1.to_ascii_lowercase());
                    }
                    cur += 1;
                } else {
                    // Glued to a word like `1ro` or `2da`: not a clean standalone index.
                    valid_block = false;
                    while cur < chars.len() && chars[cur].1.is_alphanumeric() {
                        cur += 1;
                    }
                    break;
                }
            }

            block_end = if cur < chars.len() {
                chars[cur].0
            } else {
                len
            };
            chapters.push(num);

            // Check if followed by a conjunction/range connector + another number.
            let tail = &trimmed[block_end..];
            if let Some((advance_bytes, is_range)) = match_chapter_connector(tail) {
                let next_byte = block_end + advance_bytes;
                let Some(next_ci) = chars.iter().position(|&(bp, _)| bp == next_byte) else {
                    break;
                };
                // Parse the next integer directly to handle ranges cleanly.
                let mut n_cur = next_ci;
                let n_start = chars[n_cur].0;
                while n_cur < chars.len() && chars[n_cur].1.is_ascii_digit() {
                    n_cur += 1;
                }
                let n_end = if n_cur < chars.len() {
                    chars[n_cur].0
                } else {
                    len
                };
                if let Ok(next_num) = trimmed[n_start..n_end].parse::<u64>() {
                    is_multi = true;
                    if is_range && next_num > num && next_num - num <= 200 {
                        for mid in (num + 1)..next_num {
                            chapters.push(mid);
                        }
                    }
                    // Continue loop from `next_ci` so chained ranges/lists like `1, 2 y 3` also work.
                    cur = next_ci;
                    continue;
                }
            }
            break;
        }

        if valid_block && !chapters.is_empty() {
            chapters.sort_unstable();
            chapters.dedup();
            blocks.push(FolderChapterBlock {
                start_byte: block_start,
                end_byte: block_end,
                chapters,
                sub_suffix,
                is_multi,
            });
        }

        i = cur.max(i + 1);
    }

    blocks
}

/// Builds a readable suggested series name by removing the detected chapter/range block
/// and tidying extra whitespace around it.
fn build_display_base(raw_before: &str, raw_after: &str) -> String {
    let before = raw_before.trim_end_matches(|c: char| c.is_whitespace() || c == '_');
    let after = raw_after.trim_start_matches(|c: char| c.is_whitespace() || c == '_');
    let before = before.trim_end_matches(|c: char| c == '-').trim_end();

    if before.is_empty() {
        return after.trim_start_matches(|c: char| is_separator(c)).trim().to_string();
    }
    if after.is_empty() {
        return before.trim().to_string();
    }
    format!("{} {}", before, after).trim().to_string()
}

/// Parses a folder name to detect sequential grouping candidates, supporting:
/// - Trailing indices: `"fotos playa 1"`, `"Obra Vol. 02"`, `"Tomo II"`, `"Parte B"`
/// - Intermediate indices: `"acuaman 1 -El legado"`, `"acuaman 2 -El legado"`
/// - Multi-chapter blocks / ranges: `"acuaman 1 y 2 -El legado"`, `"obra cap 1-2 final"`,
///   `"obra 01 & 02"`, `"obra 01, 02"`, `"obra 01 al 02"`
/// - Pure numeric folders (`"01"`) are NOT grouping candidates.
pub fn parse_folder_sequence(folder_name: &str) -> ParsedFolderSequence {
    let trimmed = folder_name.trim();
    if trimmed.is_empty() {
        return ParsedFolderSequence {
            display_base: String::new(),
            normalized_base: String::new(),
            index_value: None,
            index_end_value: None,
            index_suffix: None,
            chapters: Vec::new(),
            is_grouped_candidate: false,
        };
    }

    // 1. Detect numeric indices or multi-chapter/range blocks in ANY position.
    let blocks = find_folder_chapter_blocks(trimmed);
    if !blocks.is_empty() {
        // Prefer the last multi-chapter range block if present, otherwise the last numeric block.
        let chosen = blocks
            .iter()
            .rev()
            .find(|b| b.is_multi)
            .unwrap_or_else(|| blocks.last().unwrap());

        let raw_before = &trimmed[..chosen.start_byte];
        let raw_after = &trimmed[chosen.end_byte..];
        let norm_after = normalize_skeleton_part(raw_after);

        if norm_after.is_empty() {
            // Trailing index/range (e.g. "fotos playa 1", "fotos playa 1 y 2", "Obra Vol. 01").
            let trimmed_before = raw_before.trim_end_matches(is_separator);
            let stripped_base = strip_trailing_folder_keyword(trimmed_before);
            let norm_before = normalize_skeleton_part(stripped_base);
            if !norm_before.is_empty() && norm_before.chars().any(|c| c.is_alphabetic()) {
                let first = chosen.chapters.first().copied();
                let last = chosen.chapters.last().copied();
                return ParsedFolderSequence {
                    display_base: stripped_base.trim().to_string(),
                    normalized_base: norm_before,
                    index_value: first,
                    index_end_value: last,
                    index_suffix: chosen.sub_suffix,
                    chapters: chosen.chapters.clone(),
                    is_grouped_candidate: true,
                };
            }
        } else {
            // Intermediate or leading index/range (e.g. "acuaman 1 -El legado", "obra cap 1-2 final").
            let norm_before = normalize_skeleton_part(raw_before);
            let has_alpha =
                norm_before.chars().any(|c| c.is_alphabetic())
                    || norm_after.chars().filter(|c| c.is_alphabetic()).count() >= 2;
            if has_alpha {
                let skeleton = if norm_before.is_empty() {
                    format!("# {}", norm_after)
                } else {
                    format!("{} # {}", norm_before, norm_after)
                };
                let display = build_display_base(raw_before, raw_after);
                let first = chosen.chapters.first().copied();
                let last = chosen.chapters.last().copied();
                return ParsedFolderSequence {
                    display_base: display,
                    normalized_base: skeleton,
                    index_value: first,
                    index_end_value: last,
                    index_suffix: chosen.sub_suffix,
                    chapters: chosen.chapters.clone(),
                    is_grouped_candidate: true,
                };
            }
        }
    }

    // 2. Fallback for glued trailing digits (`playa1` / `cap02`) or Roman/letter suffixes.
    let trimmed_end = trimmed.trim_end_matches(is_separator);
    let Some(split_pos) = trimmed_end.rfind(|c: char| is_separator(c)) else {
        return parse_glued_folder_suffix(trimmed_end);
    };

    let raw_base = trimmed_end[..split_pos].trim_end_matches(is_separator);
    let raw_tail = trimmed_end[split_pos..].trim_start_matches(is_separator);

    if raw_base.is_empty() || raw_tail.is_empty() {
        return no_group_candidate(trimmed);
    }

    let tail_folded = fold_ascii_lower(raw_tail);

    // Check trailing Roman numeral (only if preceded by separator, e.g. `Obra II`, `Tomo IV`).
    if let Some(roman_val) = parse_roman_numeral(&tail_folded) {
        let stripped_base = strip_trailing_folder_keyword(raw_base);
        let norm = fold_ascii_lower(stripped_base).trim().to_string();
        if !norm.is_empty() {
            return ParsedFolderSequence {
                display_base: stripped_base.trim().to_string(),
                normalized_base: norm,
                index_value: Some(roman_val),
                index_end_value: Some(roman_val),
                index_suffix: None,
                chapters: vec![roman_val],
                is_grouped_candidate: true,
            };
        }
    }

    // Check trailing single letter A..Z only if preceded by a folder sequence keyword (`Parte A`, `Vol B`).
    if tail_folded.len() == 1 && tail_folded.as_bytes()[0].is_ascii_alphabetic() {
        let last_word = fold_ascii_lower(raw_base)
            .split(is_separator)
            .rfind(|w| !w.is_empty())
            .unwrap_or("")
            .to_string();
        if is_folder_sequence_keyword(&last_word) {
            let letter = tail_folded.as_bytes()[0] as char;
            let idx = (letter as u8 - b'a' + 1) as u64;
            let stripped_base = strip_trailing_folder_keyword(raw_base);
            let norm = fold_ascii_lower(stripped_base).trim().to_string();
            if !norm.is_empty() {
                return ParsedFolderSequence {
                    display_base: stripped_base.trim().to_string(),
                    normalized_base: norm,
                    index_value: Some(idx),
                    index_end_value: Some(idx),
                    index_suffix: Some(letter),
                    chapters: vec![idx],
                    is_grouped_candidate: true,
                };
            }
        }
    }

    no_group_candidate(trimmed)
}

fn parse_glued_folder_suffix(trimmed: &str) -> ParsedFolderSequence {
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let mut split_ci = chars.len();
    while split_ci > 0 && chars[split_ci - 1].1.is_ascii_digit() {
        split_ci -= 1;
    }
    if split_ci == 0 || split_ci == chars.len() {
        return no_group_candidate(trimmed);
    }
    let byte_pos = chars[split_ci].0;
    let base = &trimmed[..byte_pos];
    let digits = &trimmed[byte_pos..];
    // Require at least 2 alphabetic characters in base to avoid splitting codes like `v1` or `a2`.
    if base.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return no_group_candidate(trimmed);
    }
    let Ok(idx) = digits.parse::<u64>() else {
        return no_group_candidate(trimmed);
    };
    let norm = fold_ascii_lower(base);
    ParsedFolderSequence {
        display_base: base.to_string(),
        normalized_base: norm,
        index_value: Some(idx),
        index_end_value: Some(idx),
        index_suffix: None,
        chapters: vec![idx],
        is_grouped_candidate: true,
    }
}

/// Removes a trailing folder sequence keyword (like `Vol.` in `"Obra Vol. 1"` -> `"Obra"`),
/// but keeps it if removing it would leave an empty base (so `"Capitulo 1"` keeps `"Capitulo"`).
fn strip_trailing_folder_keyword(raw_base: &str) -> &str {
    let trimmed = raw_base.trim_end_matches(is_separator);
    let Some(split_pos) = trimmed.rfind(is_separator) else {
        return trimmed;
    };
    let before = trimmed[..split_pos].trim_end_matches(is_separator);
    let last_word = fold_ascii_lower(trimmed[split_pos..].trim_start_matches(is_separator));
    if !before.is_empty() && is_folder_sequence_keyword(&last_word) {
        before
    } else {
        trimmed
    }
}

fn no_group_candidate(original: &str) -> ParsedFolderSequence {
    ParsedFolderSequence {
        display_base: original.to_string(),
        normalized_base: fold_ascii_lower(original),
        index_value: None,
        index_end_value: None,
        index_suffix: None,
        chapters: Vec::new(),
        is_grouped_candidate: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted_names(input: &[&str]) -> (Vec<String>, f64) {
        let own: Vec<String> = input.iter().map(|s| s.to_string()).collect();
        let (ord, conf) = sort_and_score_names(&own);
        let names = ord.into_iter().map(|(i, _)| own[i].clone()).collect();
        (names, conf)
    }

    #[test]
    fn natural_sort_handles_numeric_order_and_accents() {
        let (names, conf) = sorted_names(&[
            "Capítulo 10.jpg",
            "capitulo 2.jpg",
            "Capitulo 01.jpg",
            "CAPÍTULO 3.jpg",
        ]);
        assert_eq!(
            names,
            vec![
                "Capitulo 01.jpg",
                "capitulo 2.jpg",
                "CAPÍTULO 3.jpg",
                "Capítulo 10.jpg"
            ]
        );
        assert!(conf >= 0.8, "expected high confidence, got {conf}");
    }

    #[test]
    fn avoids_false_positive_single_letter_p_in_playa_or_photo() {
        let p = parse_image_name("playa_10.jpg");
        assert_eq!(p.prefix_keyword, None);
        assert_eq!(p.primary_number, Some(10));

        let p2 = parse_image_name("photo2.png");
        assert_eq!(p2.prefix_keyword, None);
        assert_eq!(p2.primary_number, Some(2));

        let p3 = parse_image_name("p.05.png");
        assert_eq!(p3.prefix_keyword.as_deref(), Some("p"));
        assert_eq!(p3.primary_number, Some(5));

        let p4 = parse_image_name("fotos_p12.png");
        assert_eq!(p4.prefix_keyword.as_deref(), Some("p"));
        assert_eq!(p4.primary_number, Some(12));
    }

    #[test]
    fn detects_ambiguous_ties_and_lowers_confidence() {
        let (names, conf) = sorted_names(&[
            "Capitulo1Azul.jpg",
            "Capitulo1Amarillo.jpg",
            "Capitulo2.jpg",
        ]);
        assert_eq!(
            names,
            vec![
                "Capitulo1Amarillo.jpg",
                "Capitulo1Azul.jpg",
                "Capitulo2.jpg"
            ]
        );
        assert!(conf < 0.75, "expected lowered confidence on tie, got {conf}");
    }

    #[test]
    fn handles_decimal_suffixes_letters_roman_and_special_labels() {
        let (names, _) = sorted_names(&[
            "extra.png",
            "02.png",
            "01b.png",
            "01a.png",
            "1.5.png",
            "portada.png",
        ]);
        assert_eq!(
            names,
            vec![
                "portada.png",
                "01a.png",
                "01b.png",
                "1.5.png",
                "02.png",
                "extra.png"
            ]
        );

        let r = parse_image_name("Tomo IV.png");
        assert_eq!(r.primary_number, Some(4));
        let bad = parse_roman_numeral("vv");
        assert_eq!(bad, None);
    }

    #[test]
    fn parses_sequential_folder_names_conservatively() {
        let f1 = parse_folder_sequence("fotos playa 1");
        let f2 = parse_folder_sequence("fotos playa 2");
        assert!(f1.is_grouped_candidate && f2.is_grouped_candidate);
        assert_eq!(f1.normalized_base, "fotos playa");
        assert_eq!(f2.normalized_base, "fotos playa");
        assert_eq!(f1.index_value, Some(1));
        assert_eq!(f2.index_value, Some(2));

        let v1 = parse_folder_sequence("Obra Vol. 01");
        let v2 = parse_folder_sequence("Obra Vol. 02");
        assert_eq!(v1.normalized_base, "obra");
        assert_eq!(v2.normalized_base, "obra");
        assert_eq!(v1.index_value, Some(1));
        assert_eq!(v2.index_value, Some(2));

        let pa = parse_folder_sequence("Historia Parte A");
        let pb = parse_folder_sequence("Historia Parte B");
        assert_eq!(pa.normalized_base, "historia");
        assert_eq!(pb.normalized_base, "historia");
        assert_eq!(pa.index_value, Some(1));
        assert_eq!(pb.index_value, Some(2));

        // Pure numeric folders have no shared prefix -> not auto-grouped.
        let num_only = parse_folder_sequence("01");
        assert!(!num_only.is_grouped_candidate);

        // Glued suffix on folder name.
        let g1 = parse_folder_sequence("playa1");
        assert!(g1.is_grouped_candidate);
        assert_eq!(g1.normalized_base, "playa");
        assert_eq!(g1.index_value, Some(1));
    }

    #[test]
    fn groups_intermediate_indices_and_multi_chapter_ranges() {
        // Case 1: intermediate index with shared subtitle
        let a1 = parse_folder_sequence("acuaman 1 -El legado");
        let a2 = parse_folder_sequence("acuaman 2 -El legado");
        assert!(a1.is_grouped_candidate && a2.is_grouped_candidate);
        assert_eq!(a1.normalized_base, "acuaman # el legado");
        assert_eq!(a2.normalized_base, "acuaman # el legado");
        assert_eq!(a1.chapters, vec![1]);
        assert_eq!(a2.chapters, vec![2]);

        // Case 2: conjunction ("1 y 2") and single ("3")
        let m12 = parse_folder_sequence("acuaman 1 y 2 -El legado");
        let m3 = parse_folder_sequence("acuaman 3 -El legado");
        assert!(m12.is_grouped_candidate && m3.is_grouped_candidate);
        assert_eq!(m12.normalized_base, "acuaman # el legado");
        assert_eq!(m3.normalized_base, "acuaman # el legado");
        assert_eq!(m12.chapters, vec![1, 2]);
        assert_eq!(m12.index_value, Some(1));
        assert_eq!(m12.index_end_value, Some(2));
        assert_eq!(m3.chapters, vec![3]);
        assert_eq!(m3.index_value, Some(3));
        assert_eq!(m3.index_end_value, Some(3));

        // Case 3: dash range and other connectors
        let r1 = parse_folder_sequence("obra cap 1-2 final");
        let r2 = parse_folder_sequence("obra cap 3 final");
        assert_eq!(r1.normalized_base, "obra cap # final");
        assert_eq!(r2.normalized_base, "obra cap # final");
        assert_eq!(r1.chapters, vec![1, 2]);
        assert_eq!(r2.chapters, vec![3]);

        let amp = parse_folder_sequence("acuaman 01 & 02 -El legado");
        let comma = parse_folder_sequence("acuaman 01, 02 -El legado");
        let al = parse_folder_sequence("acuaman 01 al 02 -El legado");
        assert_eq!(amp.normalized_base, "acuaman # el legado");
        assert_eq!(comma.normalized_base, "acuaman # el legado");
        assert_eq!(al.normalized_base, "acuaman # el legado");
        assert_eq!(amp.chapters, vec![1, 2]);
        assert_eq!(comma.chapters, vec![1, 2]);
        assert_eq!(al.chapters, vec![1, 2]);

        // Unrelated folders with different skeletons must NOT share normalized_base
        let u1 = parse_folder_sequence("vacaciones 2023 playa");
        let u2 = parse_folder_sequence("cumpleanos 2024 casa");
        assert_ne!(u1.normalized_base, u2.normalized_base);
    }
}
