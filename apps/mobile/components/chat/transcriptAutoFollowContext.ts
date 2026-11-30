import { createContext, useContext } from "react";

const noop = () => {};

/**
 * Lets inline disclosures (accordions, tool details) tell the enclosing
 * ChatTranscript to stop auto-following to the bottom when the user opens
 * content to inspect it.
 */
export const TranscriptAutoFollowContext = createContext<() => void>(noop);

export function usePauseTranscriptAutoFollow(): () => void {
  return useContext(TranscriptAutoFollowContext);
}
