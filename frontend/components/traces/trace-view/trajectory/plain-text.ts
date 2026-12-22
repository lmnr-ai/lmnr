/** Markdown as one line of plain text, for previews. */
export const plainText = (text: string) =>
  text
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/^\s*([-+*]|\d+\.)\s+/gm, "")
    .replace(/[#>*_`~|]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
