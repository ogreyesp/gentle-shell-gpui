// Gentle Shell GPUI: keeps a skill turned off out of the prompt. Pi leaves it
// out of <available_skills>, but gentle-pi then finds it on the disk and lists
// it again in its own table ("Effective session skills: on disk, not loaded by
// Pi"). This takes out of that table what Pi's settings turn off, and out of
// the prompts a conversation saved before it was. Which are off is Pi's answer,
// read once per session as Pi does; any failure leaves the prompt as it was.
// Written by the app; edits here are overwritten.
import * as Pi from "@earendil-works/pi-coding-agent";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { existsSync, readFileSync } from "node:fs";
import { join, normalize } from "node:path";

// As gentle-pi's extensions/skill-registry.ts writes it.
const BEGIN = "<!-- gentle-pi effective skills begin -->";
const END = "<!-- gentle-pi effective skills end -->";
const ROW = /^\| `([^`]+)` \| .* \| `([^`]+)` \|$/;
// As Pi's formatSkillsForPrompt writes it.
const LISTED = / *<skill>\s*<name>(.*?)<\/name>[\s\S]*?<location>(.*?)<\/location>\s*<\/skill>\n/g;

/** Whether a skill goes, by the name and the path a prompt gives of it. */
type Goes = (name: string, path: string) => boolean;
type Off = { names: Set<string>; paths: Set<string> };
type Sections = Record<string, string | null>;
type Message = { role: string; sections?: Sections };

const key = (path: string) => (process.platform === "win32" ? normalize(path).toLowerCase() : normalize(path));
const cell = (text: string) => text.replaceAll("\\|", "|");
const plain = (text: string) =>
	text.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&quot;", '"').replaceAll("&apos;", "'").replaceAll("&amp;", "&");

/** The skills Pi's settings turn off here. Only reads: SettingsManager.create would lock the files. */
async function readOff(cwd: string, projectTrusted: boolean): Promise<Off> {
	const agentDir = Pi.getAgentDir();
	const files = { global: join(agentDir, "settings.json"), project: join(cwd, Pi.CONFIG_DIR_NAME, "settings.json") };
	const settingsManager = Pi.SettingsManager.fromStorage(
		{ withLock: (scope, use) => void use(existsSync(files[scope]) ? readFileSync(files[scope], "utf8") : undefined) },
		{ projectTrusted },
	);
	const [unread] = settingsManager.drainErrors();
	if (unread) throw unread.error;
	const found = await new Pi.DefaultPackageManager({ cwd, agentDir, settingsManager }).resolve(async () => "skip");
	const paths = found.skills.filter((skill) => !skill.enabled).map((skill) => skill.path);
	const { skills } = Pi.loadSkills({ cwd, agentDir, skillPaths: paths, includeDefaults: false });
	return { names: new Set(skills.map((skill) => skill.name)), paths: new Set(paths.map(key)) };
}

/** gentle-pi's table without the rows that go; without any left, no table. */
function withoutRows(text: string, goes: Goes): string {
	const start = text.indexOf(BEGIN);
	const end = start < 0 ? -1 : text.indexOf(END, start);
	if (end < 0) return text;
	const lines = text.slice(start, end).split("\n");
	const kept = lines.filter((line) => {
		const row = ROW.exec(line);
		return !row || !goes(cell(row[1]), cell(row[2]));
	});
	if (kept.length === lines.length) return text;
	// A row written in a way this doesn't know is still a row.
	if (kept.some((line) => line.startsWith("| `"))) return text.slice(0, start) + kept.join("\n") + text.slice(end);
	const before = text.slice(0, start).replace(/\n\n$/, "");
	const after = text.slice(end + END.length);
	return before ? before + after : after.replace(/^\n+/, "");
}

/** Pi's own list without the skills that go; null without any left. */
function withoutListed(text: string, goes: Goes): string | null {
	const kept = text.replace(LISTED, (skill, name, path) => (goes(plain(name), plain(path)) ? "" : skill));
	return kept === text || kept.includes("<skill>") ? kept : null;
}

/** The request without them in the prompts saved before they were turned off; undefined when none says them. */
function withoutSaved(messages: Message[], goes: Goes): Message[] | undefined {
	let changed = false;
	const cleaned = messages.map((message) => {
		const { addendum, skills } = message.sections ?? {};
		if (message.role !== "system" || !(addendum || skills)) return message;
		const sections = { ...message.sections };
		if (addendum) sections.addendum = withoutRows(addendum, goes);
		if (skills) sections.skills = withoutListed(skills, goes);
		if (sections.addendum === addendum && sections.skills === skills) return message;
		changed = true;
		return { ...message, sections };
	});
	if (!changed) return undefined;
	// Pi sent the whole section again when they left it. The saved one now says
	// the same, and saying it twice would take more than the skills did.
	const said = new Map<string, string | null>();
	return cleaned.flatMap((message, at) => {
		if (message.role !== "system" || !message.sections) return [message];
		const news = Object.entries(message.sections).filter(([name, text]) => (said.get(name) ?? null) !== text);
		for (const [name, text] of news) said.set(name, text);
		const { content, toolsAdded, toolsRemoved } = message as { content?: string | unknown[]; toolsAdded?: unknown[]; toolsRemoved?: unknown[] };
		const says = at === 0 || news.length > 0 || content?.length || toolsAdded?.length || toolsRemoved?.length;
		return says ? [{ ...message, sections: Object.fromEntries(news) }] : [];
	});
}

export default function gentleSkills(pi: ExtensionAPI) {
	let reading: Promise<Off> | undefined;
	let goes: Goes | undefined;
	let warned = false;

	const read = (ctx: ExtensionContext) => {
		const off = (async () => readOff(ctx.cwd, ctx.isProjectTrusted()))();
		off.catch(() => {}); // Said when it is needed.
		return off;
	};
	/** Once: the agent goes on with the prompt it had. */
	const warn = (error: unknown, ctx: ExtensionContext) => {
		if (warned) return;
		warned = true;
		// The error's own words may quote the settings: only what kind it is.
		const kind = error instanceof Error ? error.name : "Error";
		if (ctx.hasUI) ctx.ui.notify(`Skills turned off may still be listed to this agent (${kind} while reading which they are).`, "warning");
	};

	// Not awaited: it runs while the session starts.
	pi.on("session_start", (_event, ctx) => {
		reading = read(ctx);
	});

	pi.on("before_agent_start", async (event, ctx) => {
		goes = undefined;
		try {
			const off = await (reading ??= read(ctx));
			if (!off.paths.size) return;
			const options = event.systemPromptOptions;
			const loaded = new Set(options.skills.map((skill) => key(skill.filePath)));
			const rule: Goes = (name, path) => !loaded.has(key(path)) && (off.names.has(name) || off.paths.has(key(path)));
			// gentle-pi adds its table to these same options, before or after
			// this: whatever is written there is read back without the rows.
			// Nothing may have been appended yet: then there is no text.
			const clean = (text: unknown) => (typeof text === "string" ? withoutRows(text, rule) : text) as string;
			let text = clean(options.appendSystemPrompt);
			Object.defineProperty(options, "appendSystemPrompt", {
				configurable: true,
				enumerable: true,
				get: () => text,
				set: (next) => {
					text = clean(next);
				},
			});
			goes = rule;
		} catch (error) {
			warn(error, ctx);
		}
	});

	pi.on("context_with_system", (event, ctx) => {
		try {
			const messages = goes && withoutSaved(event.messages as Message[], goes);
			return messages && { messages: messages as typeof event.messages };
		} catch (error) {
			warn(error, ctx);
		}
	});
}
