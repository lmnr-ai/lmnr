type HastNode = { type?: string; tagName?: string; children?: HastNode[] };

const holdsImage = (node: HastNode | undefined): boolean =>
  !!node?.children?.some((child) => child.tagName === "img" || holdsImage(child));

/**
 * Streamdown renders an image as a block wrapper (image + hover overlay + download button), so a markdown paragraph
 * holding an image, also inside a link, must not be a `<p>`: a `<div>` inside `<p>` is invalid HTML and breaks hydration.
 */
export const paragraphTag = (node: unknown): "p" | "div" => (holdsImage(node as HastNode | undefined) ? "div" : "p");
