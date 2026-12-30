//! Whether the words an element says about itself (its label, its placeholder, its name in the page) name a password.
//! No system call here.
//!
//! For fields macOS does not know to be secret: a password shown by a "show password" button, or a plain field a page
//! hides with its style. Too much is better than too little: a field wrongly taken for a password only goes without
//! the assist. The words are never kept or logged.

/// Long enough to mean nothing else, so also inside a longer word ("loginpassword", "Passwortfeld").
const STEMS: [&str; 39] = [
    // English, and what programmers write.
    "password", "passwd", "passcode", "passphrase", "onetimecode", "onetimepass", "verificationcode", "securitycode",
    "smscode", "authcode", "accesscode",
    // German, Dutch, the Nordic languages.
    "passwort", "kennwort", "geheimzahl", "einmalcode", "sicherheitscode", "bestatigungscode", "wachtwoord",
    "toegangscode", "beveiligingscode", "verificatiecode", "passord", "losenord", "adgangskode", "salasana",
    // French, Spanish, Catalan, Galician, Basque.
    "motdepasse", "contrasen", "contrasin", "pasahitz",
    // Hungarian, Croatian and Serbian, Lithuanian, Estonian, Albanian, Turkish.
    "jelszo", "jelszav", "lozink", "slaptazod", "parool", "fjalekalim", "sifre",
    // Russian, Ukrainian and Bulgarian; Serbian; Greek.
    "парол", "лозинк", "συνθηματικ",
];

/// Whole words, or whole words in a row.
const WORDS: [&str; 57] = [
    "pass", "pwd", "pswd", "psw", "pw", "pin", "pins", "pincode", "pinkode", "pinkod", "cvv", "cvc", "cvn", "csc",
    "otp", "totp", "mfa", "2 fa", "mtan",
    "one time code", "one time pin", "one time password", "verification code", "security code", "card verification",
    "authentication code", "authenticator code", "login code", "sign in code", "access code", "sms code",
    "mot de passe", "mdp", "code secret", "code confidentiel", "code de verification", "code de securite",
    "code a usage unique",
    "clave", "codigo de seguridad", "codigo de verificacion", "codigo de seguranca", "palavra passe", "senha",
    "senhas", "codice di sicurezza", "codice di verifica", "codice segreto", "parola", "parole",
    "haslo", "hasla", "heslo", "geslo", "kodeord",
    "пин", "κωδικοσ",
];

/// Whether `text` names a password, a passcode, a PIN, a one-time code or a card's security code, in English or
/// another of the main European languages.
pub fn names_a_password(text: &str) -> bool {
    let words = format!(" {} ", words(text));
    STEMS.iter().any(|stem| words.contains(stem)) || WORDS.iter().any(|word| words.contains(&format!(" {word} ")))
}

/// `text` in small letters without their accents, one space between its words. A word ends at anything that is no
/// letter or digit, between a letter and a digit, and before a capital inside a programmer's name ("newPassword2",
/// "PINCode").
fn words(text: &str) -> String {
    let mut out = String::new();
    let mut last: Option<char> = None;
    let mut letters = text.chars().filter(|c| !is_accent(*c)).peekable();
    while let Some(c) = letters.next() {
        if !c.is_alphanumeric() {
            last = None;
            continue;
        }
        let starts = last.is_none_or(|last| {
            last.is_numeric() != c.is_numeric()
                || c.is_uppercase() && (last.is_lowercase() || letters.peek().is_some_and(|next| next.is_lowercase()))
        });
        if starts && !out.is_empty() {
            out.push(' ');
        }
        out.extend(c.to_lowercase().filter(|c| !is_accent(*c)).map(plain));
        last = Some(c);
    }
    out
}

/// An accent written as a character of its own, after its letter.
fn is_accent(c: char) -> bool {
    ('\u{300}'..='\u{36F}').contains(&c)
}

/// A small letter without its accent.
fn plain(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' | 'ģ' => 'g',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ά' => 'α',
        'έ' => 'ε',
        'ή' => 'η',
        'ί' => 'ι',
        'ό' => 'ο',
        'ύ' => 'υ',
        'ώ' => 'ω',
        'ς' => 'σ',
        c => c,
    }
}
