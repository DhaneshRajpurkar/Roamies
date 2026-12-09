// The wake phrase, "Hey Roamies": a port of WakeWord in voice/main.swift (keep the two in step). A greeting, then the
// name, at the start of something said (the text's start or after a sentence end). Near-misses the recogniser writes
// count too ("Romies", "Roamie's", "Roomies"). The name can be the user's own ("Hey Jarvis"); the greeting stays, so
// the name alone in a sentence never wakes it.

// "Okay"/"ok", "yo" and a clipped "ey"/"ay" too: the recogniser often writes a quick "hey" as one of those.
const GREETINGS: [&str; 11] = ["hey", "hi", "hay", "heya", "hiya", "ey", "ay", "yo", "okay", "ok", "hello"];
const DEFAULT_NAMES: [&str; 2] = ["roamies", "roamie"];

pub struct WakeWord {
    names: Vec<String>,
    /// The chosen name ("Jarvis"); None for Roamies.
    custom: Option<String>,
}

impl Default for WakeWord {
    fn default() -> Self {
        WakeWord { names: DEFAULT_NAMES.map(String::from).to_vec(), custom: None }
    }
}

/// A word of the text, lowercased without apostrophes ("Roamie's" -> "roamies"), and where it sits (byte offsets).
pub struct Token {
    pub word: String,
    pub start: usize,
    pub end: usize,
}

pub struct Scan {
    pub rest: Option<String>,
    pub distance: Option<usize>,
    /// No match but it looked like a try: why it missed (for the log, never the words themselves).
    pub miss: Option<&'static str>,
}

impl WakeWord {
    pub fn custom(&self) -> Option<&str> {
        self.custom.as_deref()
    }

    /// Sets the name after the greeting; None, "" or Roamies goes back to Roamies. Letters only, 4 to 20 of them (the
    /// rule in sidecar/wakename.mjs); anything else is refused (returns false) and the name stays as it was.
    pub fn set_name(&mut self, raw: Option<&str>) -> bool {
        let w: String = raw.unwrap_or("").to_lowercase().chars().filter(|c| c.is_alphabetic()).collect();
        if w.is_empty() || DEFAULT_NAMES.contains(&w.as_str()) {
            *self = WakeWord::default();
            return true;
        }
        let n = w.chars().count();
        if !(4..=20).contains(&n) {
            return false;
        }
        let mut cs = w.chars();
        self.custom = cs.next().map(|f| f.to_uppercase().chain(cs).collect());
        self.names = vec![w];
        true
    }

    /// Whether a heard word (within the allowed edits) is shaped like the name. Roamies keeps its own tuned rule.
    fn plausible(&self, heard: &str) -> bool {
        match (&self.custom, self.names.first()) {
            (Some(_), Some(n)) => heard.chars().next() == n.chars().next() && heard.chars().count() + 1 >= n.chars().count(),
            _ => heard.starts_with('r') && heard.contains('m') && heard.chars().count() >= 5,
        }
    }

    /// Edits allowed for the next word (one fewer for two words joined). A short name of the user's own must be heard
    /// exactly ("Nova" mustn't take "Nora"); 6 or 7 letters allow one edit, longer ones two.
    fn allowed_edits(&self) -> i64 {
        if self.custom.is_none() {
            return 2;
        }
        let n = self.names.first().map_or(0, |n| n.chars().count());
        if n >= 8 {
            2
        } else if n >= 6 {
            1
        } else {
            0
        }
    }

    /// Edits allowed when the name came out as two words ("teach her", "Jar vis"). Roamies keeps its own tuned rule
    /// (one fewer). A name of 6 letters or more allows one edit for the joining itself, since a split name nearly
    /// always comes back with a letter doubled or dropped where it was cut ("teach her" -> "teachher").
    fn allowed_split_edits(&self) -> i64 {
        let n = self.names.first().map_or(0, |n| n.chars().count());
        if self.custom.is_some() && n >= 6 {
            self.allowed_edits().max(1)
        } else {
            self.allowed_edits() - 1
        }
    }

    /// What was said after the phrase ("" if nothing yet), or None when the phrase isn't there.
    pub fn match_rest(&self, text: &str) -> Option<String> {
        self.scan(text).rest
    }

    /// The match, plus the closest name's edit distance after a greeting (None if no greeting).
    pub fn scan(&self, text: &str) -> Scan {
        let words = tokens(text);
        let mut closest: Option<usize> = None;
        let mut late = false;
        for i in 0..words.len().saturating_sub(1) {
            let w = &words[i];
            if !GREETINGS.contains(&w.word.as_str()) {
                continue;
            }
            let before = &text[if i == 0 { 0 } else { words[i - 1].end }..w.start];
            // Up to two stray words may come first ("um", "okay", a cough heard as "the"); live text rarely has a full stop.
            let at_start = i <= 2 || before.contains(['.', '?', '!']);
            // Only spaces or a comma between greeting and name ("Hey, Roamies").
            if !text[w.end..words[i + 1].start].chars().all(|c| c == ' ' || c == ',') {
                continue;
            }
            let mut candidates = vec![(words[i + 1].word.clone(), words[i + 1].end, self.allowed_edits())];
            // Split in two ("Roam ies", "teach her"): joined, it must be a close match.
            if i + 2 < words.len() {
                candidates.push((words[i + 1].word.clone() + &words[i + 2].word, words[i + 2].end, self.allowed_split_edits()));
            }
            for (name, end, allowed) in candidates {
                let d = self.distance(&name);
                closest = Some(closest.map_or(d, |c| c.min(d)));
                if (d as i64) <= allowed && self.plausible(&name) {
                    if !at_start {
                        late = true;
                        continue;
                    }
                    let rest = text[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
                    return Scan { rest: Some(rest.trim().to_string()), distance: Some(d), miss: None };
                }
            }
        }
        let miss = if late {
            Some("the phrase came after other words")
        } else if closest.is_some_and(|c| c <= 4) {
            Some("a greeting, then a name a few letters off")
        } else if self.names.first().and_then(|n| n.chars().next()).is_some_and(|f| words.iter().any(|w| w.word.starts_with(f) && self.distance(&w.word) <= 2)) {
            Some("the name without a greeting")
        } else {
            None
        };
        Scan { rest: None, distance: closest, miss }
    }

    fn distance(&self, word: &str) -> usize {
        self.names.iter().map(|n| edits(word, n)).min().unwrap_or(usize::MAX)
    }
}

/// What follows the first n words of the text: the wake phrase as first heard, once a later reading of it no longer
/// matches ("Hey Romies" revised to "Hey Romy is"), so it still isn't sent as part of the request.
pub fn dropping(n: usize, text: &str) -> String {
    if n == 0 {
        return text.to_string();
    }
    let words = tokens(text);
    match words.get(n) {
        Some(w) => text[w.start..].trim().to_string(),
        None => String::new(),
    }
}

pub fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let push = |s: usize, e: usize, out: &mut Vec<Token>| {
        let w: String = text[s..e].to_lowercase().chars().filter(|&c| c != '\'' && c != '\u{2019}').collect();
        if !w.is_empty() {
            out.push(Token { word: w, start: s, end: e });
        }
    };
    for (i, c) in text.char_indices() {
        let in_word = c.is_alphanumeric() || ((c == '\'' || c == '\u{2019}') && start.is_some());
        if in_word {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            push(s, i, &mut out);
        }
    }
    if let Some(s) = start {
        push(s, text.len(), &mut out);
    }
    out
}

fn edits(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return a.len().max(b.len());
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = prev.clone();
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cases from `voice --test-wake` (voice/main.swift).
    fn check(w: &WakeWord, text: &str, want: Option<&str>) {
        assert_eq!(w.match_rest(text).as_deref(), want, "{text:?}");
    }

    #[test]
    fn the_phrase_and_its_near_misses() {
        let w = WakeWord::default();
        for (text, want) in [
            ("Hey Roamies", Some("")),
            ("Hey Roamies, open Safari.", Some("open Safari.")),
            ("hey roamies open safari", Some("open safari")),
            ("Hey, Roamies.", Some("")),
            ("Hi Roamies what time is it?", Some("what time is it?")),
            ("Hey Romies", Some("")),
            ("Hey Roamie's, open Notes", Some("open Notes")),
            ("Hey Roamie", Some("")),
            ("Hey Roomies, play some music", Some("play some music")),
            ("Hey Romi's", Some("")),
            ("Hey, Romees.", Some("")),
            ("Hey Romy's", None),
            ("Hey roam ies, hello", Some("hello")),
            ("That's it. Hey Roamies, open Mail", Some("open Mail")),
            ("HEY ROAMIES! What's on today?", Some("What's on today?")),
            ("Hey Roamies\u{2019} open notes", Some("open notes")),
            ("Hey Ronnie", None),
            ("Hey Robbie, come here", None),
            ("Hey Rome", None),
            ("Hey rooms", None),
            ("Hey ramen", None),
            ("Hey Remy", None),
            ("Hey rhymes", None),
            ("Hey room is ready", None),
            ("Roamies is great", None),
            ("I told him hey Roamies", None),
            ("Um hey Roamies, open Mail", Some("open Mail")),
            ("Okay, hi Roamies", Some("")),
            ("The hey Romies what time is it", Some("what time is it")),
            ("So I said hey Roamies", None),
            ("Hey there", None),
            ("Hey", None),
            ("Hey. Roamies", None),
            ("", None),
        ] {
            check(&w, text, want);
        }
    }

    #[test]
    fn dropping_takes_the_first_words_off() {
        assert_eq!(dropping(2, "Hey Romy's, what time is it?"), "what time is it?");
        assert_eq!(dropping(2, "Hey Romy's"), "");
        assert_eq!(dropping(3, "Um hey Romy's open Mail"), "open Mail");
        assert_eq!(dropping(0, "open Mail"), "open Mail");
    }

    #[test]
    fn a_name_of_the_users_own() {
        let mut w = WakeWord::default();
        assert!(!w.set_name(Some("Bob")));
        assert!(!w.set_name(Some("a really very long name for this")));
        assert!(w.set_name(Some("Jarvis")));
        assert_eq!(w.custom(), Some("Jarvis"));
        for (text, want) in [
            ("Hey Jarvis", Some("")),
            ("Hey Jarvis, open Safari.", Some("open Safari.")),
            ("hi jarvis what time is it", Some("what time is it")),
            ("Hey Jervis, open Notes", Some("open Notes")),
            ("Hey Jar vis, hello", Some("hello")),
            ("Hey Travis", None),
            ("Hey Service", None),
            ("Hey Roamies", None),
            ("Jarvis is great", None),
            ("I told him hey Jarvis", None),
        ] {
            check(&w, text, want);
        }
        assert!(w.set_name(Some("Teacher")));
        for (text, want) in [
            ("Hey Teacher", Some("")),
            ("Hey teach her, open YouTube", Some("open YouTube")),
            ("Okay teacher what time is it", Some("what time is it")),
            ("Ok, teacher.", Some("")),
            ("Yo teacher", Some("")),
            ("Ey teacher", Some("")),
            ("Hey Teachers", Some("")),
            ("Hey preacher", None),
            ("Hey cheater", None),
            ("Hey Peter", None),
            ("Teacher", None),
            ("A teacher came by", None),
            ("So I said hey teacher", None),
        ] {
            check(&w, text, want);
        }
        assert_eq!(w.scan("Teacher, open Mail").miss, Some("the name without a greeting"));
        assert_eq!(w.scan("So I said hey teacher").miss, Some("the phrase came after other words"));
        assert!(w.set_name(Some("Nova")));
        check(&w, "Hey Nova, play music", Some("play music"));
        check(&w, "Hey Nora", None);
        assert!(w.set_name(Some("")));
        assert_eq!(w.custom(), None);
        check(&w, "Hey Roamies, open Mail", Some("open Mail"));
        check(&w, "Hey Jarvis", None);
        assert!(w.set_name(None));
    }
}
