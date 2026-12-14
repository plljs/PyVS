export interface CatalogAgent {
  id: string;
  name: string;
  mentionName?: string;
  model: string;
  enabled: boolean;
}

export interface AgentCatalogFamily {
  id: string;
  name: string;
  agents: CatalogAgent[];
}

export interface AgentCatalogCategory {
  id: string;
  name: string;
  families: AgentCatalogFamily[];
}

interface CatalogLocation {
  categoryKey: string;
  familyKey: string;
}

type Translate = (key: string) => string;

const locations: Record<string, CatalogLocation> = {
  'general-purpose': { categoryKey: 'general', familyKey: 'coreAgents' },
  'statusline-setup': { categoryKey: 'general', familyKey: 'coreAgents' },
  'poem-code-guide': { categoryKey: 'general', familyKey: 'coreAgents' },
  'builtin-mcp-cad-mcp': { categoryKey: 'engineeringCad', familyKey: 'cadDrafting' },
  'builtin-mcp-drawio': { categoryKey: 'engineeringCad', familyKey: 'diagramming' },
  'builtin-mcp-blender': { categoryKey: 'engineeringCad', familyKey: 'threeDimensional' },
};

const nameKeys: Record<string, string> = {
  'general-purpose': 'generalPurpose',
  'statusline-setup': 'statuslineSetup',
  'poem-code-guide': 'poemGuide',
  'builtin-mcp-cad-mcp': 'cadMcp',
  'builtin-mcp-drawio': 'drawio',
  'builtin-mcp-blender': 'blender',
  'builtin-skill-scientific-figure-shapes': 'scientificFigureShapes',
  'builtin-skill-gsap-core': 'gsapCore',
  'builtin-skill-gsap-frameworks': 'gsapFrameworks',
  'builtin-skill-gsap-performance': 'gsapPerformance',
  'builtin-skill-gsap-plugins': 'gsapPlugins',
  'builtin-skill-gsap-react': 'gsapReact',
  'builtin-skill-gsap-scrolltrigger': 'gsapScrollTrigger',
  'builtin-skill-gsap-timeline': 'gsapTimeline',
  'builtin-skill-gsap-utils': 'gsapUtils',
};

function locationForAgent(id: string): CatalogLocation {
  if (locations[id]) return locations[id];
  const skill = id.replace(/^(builtin-skill-|skill:)/, '');

  if (/^(kami-deck|replit-deck|simple-deck|open-design-landing-deck)/.test(skill)) {
    return { categoryKey: 'presentationDocs', familyKey: 'ppt' };
  }
  if (/^gsap-/.test(skill)) return { categoryKey: 'motionVideo', familyKey: 'gsap' };
  if (/^(animate|animation-|find-animation|improve-animations|review-animations|sprite-animation|motion-frames)/.test(skill)) {
    return { categoryKey: 'motionVideo', familyKey: 'generalMotion' };
  }
  if (/^(video-|jianying-editor)/.test(skill)) return { categoryKey: 'motionVideo', familyKey: 'videoCreation' };
  if (/^(frontend-|web-|ui-|design-|wireframe|prototype|mobile-|apple-design|pick-ui-library|impeccable-design-polish|redesign-skill|tweaks)/.test(skill)) {
    return { categoryKey: 'webProduct', familyKey: 'uiPrototype' };
  }
  if (/^(archify|diagram-design|dashboard|flowai-|github-dashboard|social-media-dashboard|trading-analysis-dashboard|worker-visualizer)/.test(skill)) {
    return { categoryKey: 'webProduct', familyKey: 'architectureDashboards' };
  }
  if (/^(orbit-|github-|poem|updateconfig|keybindings|verify|debug|rust|loop|skillify|scheduleremoteagents|batch|stuck|remember|simplify)/.test(skill)) {
    return { categoryKey: 'developmentAutomation', familyKey: 'developmentWorkflow' };
  }
  if (/^(write-swift|eng-runbook|pm-spec|output-skill|template_ingest)/.test(skill)) {
    return { categoryKey: 'developmentAutomation', familyKey: 'engineeringDocs' };
  }
  if (/^(finance-|dcf-|ib-|invoice|team-okrs|hr-|kanban|meeting-notes|weekly-update)/.test(skill)) {
    return { categoryKey: 'businessOffice', familyKey: 'operationsCollaboration' };
  }
  if (/^(copywriting|blog-post|email-marketing|social-|brainstorming|creative-director|writing-guidelines|x-research)/.test(skill)) {
    return { categoryKey: 'contentMarketing', familyKey: 'copyGrowth' };
  }
  if (/^(image-poster|magazine-poster|color-expert|audio-jingle|brand|banner-design)/.test(skill)) {
    return { categoryKey: 'contentMarketing', familyKey: 'visualBrand' };
  }
  return { categoryKey: 'other', familyKey: 'builtInSkills' };
}

function stableId(label: string): string {
  return label.toLowerCase().replace(/[^a-z0-9\u4e00-\u9fff]+/g, '-');
}

function canonicalAgentId(id: string): string {
  return id.replace(/_/g, '-');
}

// Runtime names are intentionally allowed to come from older versions of the
// CLI. Keep the picker readable even when a newly bundled capability has not
// received a dedicated translation key yet.
function readableFallbackName(agent: CatalogAgent, t: Translate): string {
  if (agent.name && !/^builtin-(skill|mcp)-/i.test(agent.name)) return agent.name;
  const raw = canonicalAgentId(agent.id).replace(/^builtin-(skill|mcp)-/i, '');
  const words = raw.split('-').filter(Boolean).map((word) => word.charAt(0).toUpperCase() + word.slice(1));
  const label = words.join(' ');
  return agent.id.startsWith('builtin-mcp-')
    ? `${t('agentCatalog.fallback.mcp')}：${label}`
    : `${t('agentCatalog.fallback.skill')}：${label}`;
}

export function buildAgentCatalog(agents: CatalogAgent[], query: string, t: Translate): AgentCatalogCategory[] {
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const grouped = new Map<string, Map<string, CatalogAgent[]>>();

  for (const agent of agents) {
    const canonicalId = canonicalAgentId(agent.id);
    const location = locationForAgent(canonicalId);
    const category = t(`agentCatalog.category.${location.categoryKey}`);
    const family = t(`agentCatalog.family.${location.familyKey}`);
    const displayName = nameKeys[canonicalId]
      ? t(`agentCatalog.name.${nameKeys[canonicalId]}`)
      : readableFallbackName(agent, t);
    const searchable = `${displayName} ${agent.name} ${agent.id} ${category} ${family}`.toLocaleLowerCase();
    if (normalizedQuery && !searchable.includes(normalizedQuery)) continue;
    const families = grouped.get(category) || new Map<string, CatalogAgent[]>();
    families.set(family, [...(families.get(family) || []), {
      ...agent,
      name: displayName,
      mentionName: agent.name,
    }]);
    grouped.set(category, families);
  }

  return [...grouped.entries()]
    .sort(([left], [right]) => left.localeCompare(right, 'zh-Hans-CN'))
    .map(([category, families]) => ({
      id: stableId(category),
      name: category,
      families: [...families.entries()]
        .sort(([left], [right]) => left.localeCompare(right, 'zh-Hans-CN'))
        .map(([family, entries]) => ({
          id: `${stableId(category)}:${stableId(family)}`,
          name: family,
          agents: [...entries].sort((left, right) => left.name.localeCompare(right.name, 'zh-Hans-CN')),
        })),
    }));
}
