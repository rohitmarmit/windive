"""What a push-to-talk recording asks for, before anything is planned.

  heard_speech(pcm, rate)   False for silence: nothing is transcribed (or sent
                            to a cloud speech service) for a recording without
                            a single loud enough moment
  clean_transcript(text)    drops the non-speech tags speech-to-text writes for
                            noise ("[BLANK_AUDIO]", "(coughing)", "[gunshot]", "♪")
  is_stop(text)             True when the whole utterance is a stop word
                            ("stop", "arrête", "توقف" ...): the session stops
                            the running task instead of starting a new one

Stop words are whole utterances only, so "stop the timer" stays a task.
"""

from __future__ import annotations

import re
import unicodedata

from .vad import rms_dbfs

# Quieter than this in every 30 ms window: digital or near silence. Far below
# speech from any microphone (about -40 to -15 dBFS), so a quiet speaker
# still gets through; a noisy room does too and is left to the transcript check.
SILENCE_DBFS = -55.0
_WINDOW_S = 0.03


def heard_speech(pcm: bytes, rate: int) -> bool:
    step = max(2, int(rate * _WINDOW_S) * 2)
    return any(rms_dbfs(pcm[i : i + step]) > SILENCE_DBFS for i in range(0, len(pcm), step))


# [BLANK_AUDIO], [ Silence ], (coughs), (music), *laughs*, ♪ ... ♪
_TAGS = re.compile(r"\[[^\]]*\]|\([^)]*\)|\*[^*]*\*|[♪♫]+")


def clean_transcript(text: str) -> str:
    """The spoken words only; "" when the transcript holds nothing but noise tags."""
    words = _TAGS.sub(" ", text or "")
    if not any(unicodedata.category(ch)[0] in "LN" for ch in words):
        return ""
    return " ".join(words.split())


def _norm(text: str) -> str:
    """Lower case, no punctuation except ' and -, no combining marks (Arabic
    short vowels, decomposed accents), single spaces."""
    s = unicodedata.normalize("NFD", text.replace("’", "'").lower())
    s = "".join(
        " " if unicodedata.category(ch)[0] == "P" and ch not in "'-" else ch
        for ch in s
        if unicodedata.category(ch) != "Mn"
    )
    return " ".join(s.split()).strip(" '-")


_STOP_WORDS = {
    # English
    "stop",
    "stop it",
    "stop now",
    "stop that",
    "stop stop",
    "cancel",
    "cancel that",
    "cancel it",
    "abort",
    "halt",
    "never mind",
    "nevermind",
    "freeze",
    # French
    "arrête",
    "arrete",
    "arrêtez",
    "arretez",
    "arrête-toi",
    "arrête toi",
    "arrête ça",
    "stoppe",
    "annule",
    "annuler",
    # Spanish, Portuguese
    "para",
    "pare",
    "detente",
    "alto",
    "cancela",
    "basta",
    "parar",
    # German
    "stopp",
    "abbrechen",
    "aufhören",
    "hör auf",
    # Arabic (with and without the article and hamza forms)
    "توقف",
    "وقف",
    "قف",
    "أوقف",
    "اوقف",
    "كفى",
    "إلغاء",
    "الغاء",
    "ألغ",
    "الغ",
    # Hindi, Chinese, Japanese, Korean, Russian
    "रुको",
    "बंद करो",
    "रुक जाओ",
    "停",
    "停止",
    "停下",
    "别动",
    "取消",
    "止めて",
    "やめて",
    "ストップ",
    "止まれ",
    "멈춰",
    "그만",
    "정지",
    "стоп",
    "остановись",
    "хватит",
    "отмена",
}
_STOP_WORDS = {_norm(w) for w in _STOP_WORDS}
_POLITE = r"hey|ok|okay|please|windive|s'il te plait|por favor|bitte|من فضلك"
_LEAD = re.compile(rf"^(?:(?:{_POLITE})\s+)+")
_TRAIL = re.compile(rf"(?:\s+(?:{_POLITE}))+$")


def is_stop(text: str) -> bool:
    s = _norm(clean_transcript(text))
    s = _TRAIL.sub("", _LEAD.sub("", s)).strip()
    if s in _STOP_WORDS:
        return True
    # "stop, stop" / "arrête arrête"
    parts = s.split()
    return len(parts) in (2, 3) and len(set(parts)) == 1 and parts[0] in _STOP_WORDS


# Hands-free listening hears the whole room: only speech that starts with the
# wake word is a request. Speech-to-text writes the name many ways (checked
# with Parakeet and Whisper): "Windive", "Wind dive", "Windiv", "Win dive".
# "Window" is left out: it starts everyday speech.
_WAKE = re.compile(
    r"^\W*(?:(?:hey|hi|ok|okay|o\.k\.)[\s,]+)?"
    r"(?:win|wind|wynn|wen)[\s-]*(?:dive|dives|div|dived|diver|drive)\b[\s,.:;!?-]*",
    re.IGNORECASE,
)


_YES = re.compile(
    r"^(?:yes|yeah|yep|yup|sure|ok|okay|allow|allow it|go ahead|do it|confirm|approve|proceed)"
    r"(?:[\s,]+(?:please|go ahead|do it|allow it))?$"
)
_NO = re.compile(r"^(?:no|nope|nah|deny|don't|do not|cancel|don't do it|do not do it)(?:[\s,]+please)?$")


_BYE = re.compile(
    r"^(?:(?:ok|okay|alright|all right)[\s,]+)?"
    r"(?:thanks|thank you|that's all|that is all|that's it|go to sleep|goodbye|bye|bye bye|stop listening|"
    r"we're done|i'm done|nothing else|never mind)(?:[\s,]+(?:windive|for now|thanks|thank you))?$"
)


def ends_conversation(text: str) -> bool:
    """Hands-free: "thanks", "that's all", "go to sleep", "goodbye": the
    person is done talking to WinDive, which waits for its name again."""
    said = re.sub(r"[^\w\s']", " ", clean_transcript(text).lower().replace("\u2019", "'"))
    return _BYE.match(" ".join(said.split())) is not None


def answer(text: str) -> bool | None:
    """A spoken answer to a question WinDive asked: True for "yes" / "allow" /
    "go ahead", False for "no" / "deny" / "cancel", None for anything else.
    The wake word is optional; the whole utterance must be the answer."""
    said = clean_transcript(text)
    m = _WAKE.match(said)
    if m is not None:
        said = said[m.end() :]
    said = re.sub(r"[^\w\s']", " ", said.lower().replace("\u2019", "'"))
    said = " ".join(said.split())
    if _YES.match(said):
        return True
    if _NO.match(said):
        return False
    return None


def addressed(text: str) -> str | None:
    """Hands-free: the request after the wake word ("WinDive, open the
    settings" -> "open the settings"), or None when the speech does not start
    with it (someone talking nearby, the TV). The wake word alone is "" (it
    was called, but asked nothing)."""
    m = _WAKE.match(clean_transcript(text))
    return None if m is None else m.string[m.end() :].strip()
