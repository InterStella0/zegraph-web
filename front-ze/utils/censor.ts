import {
    asteriskCensorStrategy,
    englishDataset,
    englishRecommendedTransformers,
    keepStartCensorStrategy,
    RegExpMatcher,
    TextCensor,
} from 'obscenity';

// Player names and infraction reasons are written by players and server admins, not us, but ad networks
// hold the page owner responsible for them. The recommended transformers also catch leetspeak and repeated
// letters ("fvck", "fuuuck"), but not letters spaced apart. English only: other languages pass through.
const matcher = new RegExpMatcher({...englishDataset.build(), ...englishRecommendedTransformers});
const censor = new TextCensor().setStrategy(keepStartCensorStrategy(asteriskCensorStrategy()));

/** Replaces profanity and slurs with asterisks, keeping each word's first letter. */
export function censorText<T extends string | null | undefined>(text: T): T {
    if (!text) return text;
    return censor.applyTo(text, matcher.getAllMatches(text)) as T;
}
