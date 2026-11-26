// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

import { DeckTreeNode } from "@generated/anki/decks_pb";
import { describe, expect, it } from "vitest";

import { collapsedAncestors, findNode, flattenTree, isFreshCollection } from "./decks";

/** A tree node as rslib sends it: only the last part of the name. */
function node(id: number, name: string, level: number, extra: Partial<DeckTreeNode> = {}): DeckTreeNode {
    return new DeckTreeNode({ deckId: BigInt(id), name, level, ...extra });
}

function tree(): DeckTreeNode {
    return new DeckTreeNode({
        deckId: 0n,
        name: "",
        level: 0,
        children: [
            node(1, "Default", 1, { newCount: 2 }),
            node(10, "Japanese", 1, {
                collapsed: true,
                reviewCount: 5,
                children: [
                    node(11, "Vocab", 2),
                    node(12, "Kanji", 2, { collapsed: true, children: [node(13, "Radicals", 3)] }),
                ],
            }),
            node(20, "Music", 1, { children: [node(21, "Theory", 2)] }),
        ],
    });
}

describe("flattenTree", () => {
    it("lists visible rows in order and hides collapsed children", () => {
        const rows = flattenTree(tree());
        expect(rows.map((r) => r.shortName)).toEqual(["Default", "Japanese", "Music", "Theory"]);
        expect(rows[1]).toMatchObject({ collapsed: true, hasChildren: true, reviewCount: 5, level: 1 });
        expect(rows[3]).toMatchObject({ name: "Music::Theory", level: 2, hasChildren: false });
    });

    it("builds each row's full name from its parents", () => {
        const open = tree();
        open.children[1].collapsed = false;
        open.children[1].children[1].collapsed = false;
        expect(flattenTree(open).map((r) => [r.name, r.shortName])).toEqual([
            ["Default", "Default"],
            ["Japanese", "Japanese"],
            ["Japanese::Vocab", "Vocab"],
            ["Japanese::Kanji", "Kanji"],
            ["Japanese::Kanji::Radicals", "Radicals"],
            ["Music", "Music"],
            ["Music::Theory", "Theory"],
        ]);
    });
});

describe("collapsedAncestors", () => {
    it("lists the collapsed decks hiding a deck, outermost first", () => {
        expect(collapsedAncestors(tree(), 13n)).toEqual([10n, 12n]);
        expect(collapsedAncestors(tree(), 11n)).toEqual([10n]);
    });

    it("is empty for a visible or unknown deck", () => {
        expect(collapsedAncestors(tree(), 21n)).toEqual([]);
        expect(collapsedAncestors(tree(), 10n)).toEqual([]);
        expect(collapsedAncestors(tree(), 99n)).toEqual([]);
    });
});

describe("findNode", () => {
    it("finds nested decks", () => {
        expect(findNode(tree(), 12n)?.name).toBe("Kanji");
        expect(findNode(tree(), 99n)).toBeUndefined();
    });
});

describe("isFreshCollection", () => {
    it("is true only while no deck holds any card", () => {
        const fresh = new DeckTreeNode({ children: [node(1, "Default", 1)] });
        expect(isFreshCollection(fresh)).toBe(true);
        const emptyDecks = new DeckTreeNode({ children: [node(1, "Default", 1), node(2, "Demo", 1)] });
        expect(isFreshCollection(emptyDecks)).toBe(true);
        const used = new DeckTreeNode({ children: [node(1, "Default", 1, { totalIncludingChildren: 3 })] });
        expect(isFreshCollection(used)).toBe(false);
        expect(isFreshCollection(new DeckTreeNode({ children: [] }))).toBe(true);
    });
});
