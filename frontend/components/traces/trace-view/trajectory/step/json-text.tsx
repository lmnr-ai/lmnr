// A string followed by a colon: a key of an object.
const KEY = /("(?:[^"\\]|\\.)*")(?=\s*:)/;
// Every key is an element of its own, which a huge output can do without.
const MAX_LENGTH = 50_000;

/** Text as written, with the keys coloured, as in the span view, when it is JSON. */
export default function JsonText({ text }: { text: string }) {
  if (text.length > MAX_LENGTH || !/^\s*[[{]/.test(text)) return text;
  // Split by a capturing group: every other piece is a key.
  return text.split(KEY).map((piece, i) =>
    i % 2 === 1 ? (
      <span key={i} className="text-primary-text">
        {piece}
      </span>
    ) : (
      piece
    )
  );
}
