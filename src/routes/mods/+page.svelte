<script lang="ts">
  import { get } from "svelte/store";
  import {
    addModIoMod,
    addModToCollection,
    removeModFromCollection,
    applyProfile,
    createCollection,
    getConfig,
    getArchivePakFiles,
    getArchiveUe4ssMods,
    getInstalledModGroups,
    getProfile,
    installLocalMod,
    launchGameWithGroups,
    listProfiles,
    saveProfile,
    setModTags,
    deleteTag,
    syncModLinks,
    uninstallArchive,
    uninstallMod,
    uninstallMods,
    modUsedByProfiles,
    updateModDisplayName,
    updateModSourceUrl,
    getAddonMap,
    getTags,
    setAddonMap,
    getBrokenMods,
    setModBroken,
    clearModBroken,
    getNoWorldGenMods,
    setModNoWorldGen,
    clearModNoWorldGen,
    fileExists,
    revealInFileManager,
    refreshModMetadata,
    setUe4ssLaunchOption,
    ue4ssLaunchOptionStatus,
    type ModUpdateInfo,
  } from "#lib/api/commands.js";
  import { ue4ssBannerDismissed } from "#lib/stores/ue4ssBannerDismissed.js";
  import AddModModal from "#lib/components/AddModModal.svelte";
  import { addModpackPanelStore } from "#lib/stores/addModpackPanelStore.js";
  import { pendingInstall } from "#lib/stores/pendingInstall.js";
  import PakFileSelectionModal from "#lib/components/PakFileSelectionModal.svelte";
  import {
    pakSelectionStore,
    requestPakSelection,
  } from "#lib/stores/pakSelection.js";
  import Ue4ssModSelectionModal from "#lib/components/Ue4ssModSelectionModal.svelte";
  import {
    ue4ssModSelectionStore,
    requestUe4ssModSelection,
  } from "#lib/stores/ue4ssModSelection.js";
  import NexusFileSelectionModal from "#lib/components/NexusFileSelectionModal.svelte";
  import { nexusFileSelectionStore } from "#lib/stores/nexusFileSelection.js";
  import NexusFreeDownloadModal from "#lib/components/NexusFreeDownloadModal.svelte";
  import { listen } from "@tauri-apps/api/event";
  import {
    checkModUpdatesOnce,
    modUpdatesStore,
  } from "#lib/stores/modUpdates.js";
  import ManageAddOnsModal from "#lib/components/ManageAddOnsModal.svelte";
  import Ue4ssModConfigModal from "#lib/components/Ue4ssModConfigModal.svelte";
  let showAddOnsModal = false;
  let selectedModName = "";
  let selectedAddOns: InstalledModFile[] = [];
  let showUe4ssConfigModal = false;
  let ue4ssConfigModName = "";
  function openUe4ssConfigModal(modName: string) {
    ue4ssConfigModName = modName;
    showUe4ssConfigModal = true;
  }
  function closeUe4ssConfigModal() {
    showUe4ssConfigModal = false;
    ue4ssConfigModName = "";
    refresh();
  }
  /// UE4SS script-mod folder names inside an installed group, derived from
  /// the `ue4ss/Mods/<mod>/...` relative paths (the group name itself is the
  /// source archive name). `shared` is the Lua library, not a mod.
  function ue4ssModFolderNames(
    group: Pick<InstalledModGroup, "files">,
  ): string[] {
    const names = new Set<string>();
    for (const file of group.files) {
      const rel = file.relativePath;
      if (!rel) continue;
      const match = rel.match(/^ue4ss\/Mods\/([^/]+)\//);
      if (match && match[1].toLowerCase() !== "shared") names.add(match[1]);
    }
    return [...names].sort((a, b) =>
      a.toLowerCase().localeCompare(b.toLowerCase()),
    );
  }
  let addonMap: Record<string, string[]> = {};
  function openAddOnsModal(modName: string) {
    selectedModName = modName;
    selectedAddOns = getAddOnsForMod(modName);
    showAddOnsModal = true;
  }

  function closeAddOnsModal() {
    showAddOnsModal = false;
    selectedModName = "";
    selectedAddOns = [];
    refresh();
  }

  async function handleAddAddOns(event: CustomEvent) {
    const files = event.detail.files || [];
    const newAddOns = files.map((f: any) => ({
      name: typeof f === "string" ? f.split(/[\\/]/).pop() : f.name,
      path: typeof f === "string" ? f : f.path || f.name,
      exists: true,
    }));

    // Install add-on files
    for (const addOn of newAddOns) {
      try {
        await installLocalMod(addOn.path);
        toastStore.success(`Installed add-on: ${addOn.name}`);
      } catch (e) {
        toastStore.error(`Failed to install add-on: ${addOn.name}`);
      }
    }

    // Link the new addon archives to the parent in the addon_map
    const newArchiveNames = newAddOns.map((a: { name: string }) => a.name);
    addonMap[selectedModName] = [
      ...new Set([...(addonMap[selectedModName] ?? []), ...newArchiveNames]),
    ];
    await setAddonMap(addonMap);

    // Refresh - backend repopulates addonFiles and modsForActiveProfile is
    // reloaded from disk (installLocalMod added each addon to the profile).
    await refresh();

    // If adding add-ons gave this mod a .sav, drop the exemption so the
    // missing-world-gen warning can reflect reality on the next refresh.
    const parentGroup = modGroups.find((g) => g.name === selectedModName);
    if (
      parentGroup &&
      noWorldGenSet.has(selectedModName) &&
      groupHasSav(parentGroup)
    ) {
      try {
        await clearModNoWorldGen(selectedModName);
        noWorldGenSet = new Set(await getNoWorldGenMods());
      } catch (e) {
        toastStore.error(`Failed to clear world-gen exemption: ${String(e)}`);
      }
    }

    selectedAddOns = getAddOnsForMod(selectedModName);

    // installLocalMod adds each addon to the active profile directly, but addons
    // must only be linked via their parent. Strip all known addon archives from
    // the profile now that addonMap is fresh (set by refresh()).
    const allAddonArchives = new Set(Object.values(addonMap).flat());
    const cleanedProfile = modsForActiveProfile.filter(
      (n) => !allAddonArchives.has(n),
    );
    if (cleanedProfile.length !== modsForActiveProfile.length) {
      await persistActiveProfileEnabledGroups(cleanedProfile);
      modsForActiveProfile = cleanedProfile;
    }

    // Sync: creates addon symlinks only if the parent is enabled.
    if (hasGamePath && !linkOnLaunchOnly) {
      await syncModLinks(getFullSyncList(modsForActiveProfile));
    }
  }

  async function handleRemoveAddOn(event: CustomEvent) {
    const idx = event.detail.index;
    if (idx < 0) return;

    const removedAddOn = selectedAddOns[idx];
    selectedAddOns = selectedAddOns
      .slice(0, idx)
      .concat(selectedAddOns.slice(idx + 1));

    // Update addon_map: remove by archive name if available, else by file name
    const archiveName = removedAddOn?.archiveName;
    if (archiveName) {
      const updated = (addonMap[selectedModName] ?? []).filter(
        (n) => n !== archiveName,
      );
      if (updated.length === 0) {
        delete addonMap[selectedModName];
      } else {
        addonMap[selectedModName] = updated;
      }
      await setAddonMap(addonMap);
      try {
        // Add-on removal is final too: the user removed the file on purpose.
        await (archiveName
          ? uninstallArchive(archiveName, true)
          : uninstallMod(removedAddOn.name, true));
        toastStore.success(`Removed add-on: ${removedAddOn.name}`);
      } catch (e) {
        toastStore.error(`Failed to remove add-on: ${removedAddOn.name}`);
      }
    } else if (removedAddOn) {
      try {
        await uninstallMod(removedAddOn.name, true);
        toastStore.success(`Removed add-on: ${removedAddOn.name}`);
      } catch (e) {
        toastStore.error(`Failed to remove add-on: ${removedAddOn.name}`);
      }
    }

    await refresh();
    selectedAddOns = getAddOnsForMod(selectedModName);

    if (hasGamePath && !linkOnLaunchOnly) {
      await syncModLinks(getFullSyncList(modsForActiveProfile));
    }
  }
  import ItemPickerModal from "#lib/components/ItemPickerModal.svelte";
  import BrokenModModal from "#lib/components/BrokenModModal.svelte";
  import ConfirmModal from "#lib/components/ConfirmModal.svelte";
  import SourceIcon from "#lib/components/SourceIcon.svelte";
  import CustomSelect from "#lib/components/CustomSelect.svelte";
  import CustomMenu from "#lib/components/CustomMenu.svelte";
  import type { MenuItem } from "#lib/components/CustomMenu.svelte";
  import { importLogStore } from "#lib/stores/importLogStore.js";
  import { manualDownloadStore } from "#lib/stores/manualDownloadStore.js";
  import { modAddQueueStore } from "#lib/stores/modAddQueue.js";
  import { modSortOrder } from "#lib/stores/modSortOrder.js";
  import { showBroken } from "#lib/stores/showBroken.js";
  import { toastStore } from "#lib/stores/toast.js";
  import {
    incognitoMode,
    wizardScreenshotMode,
    DUMMY_MOD_GROUPS,
    DUMMY_PROFILE_MODS,
    DUMMY_COLLECTIONS,
    DUMMY_COLLECTION_COLORS,
    DUMMY_TAGS,
    DUMMY_MOD_UPDATES,
    DUMMY_BROKEN_MODS,
  } from "#lib/stores/incognitoMode.js";
  import { formatDistanceToNow } from "date-fns";
  import { isMapTag } from "#lib/utils/mapTags.js";
  import { formatBytes } from "#lib/utils/format.js";
  import {
    describeUninstallOutcome,
    uninstallProfileWarning,
    uninstallTargetFor,
  } from "#lib/utils/uninstall.js";
  import { escapeHtml } from "#lib/utils/escapeHtml.js";
  import type {
    InstalledModGroup,
    InstalledModFile,
    Profile,
    UninstallOutcome,
  } from "#lib/types/index.js";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import {
    AlertTriangle,
    ArrowUp,
    ArrowUpCircle,
    Calendar,
    Copy,
    ExternalLink,
    Globe,
    GlobeOff,
    Layers,
    Library,
    Link as LinkIcon,
    Pencil,
    Plus,
    Shield,
    Tag,
    Terminal,
    Trash2,
    WrenchOff,
    X,
  } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { registerTourActions } from "#lib/tour/registry.js";

  let modGroups: (InstalledModGroup & { addonFiles?: InstalledModFile[] })[] =
    [];
  // Add-on helpers
  function getAddOnsForMod(modName: string): InstalledModFile[] {
    return modGroups.find((g) => g.name === modName)?.addonFiles ?? [];
  }

  // Returns enabled archive names plus addon archive names for each enabled mod,
  // so syncModLinks also creates/removes addon symlinks correctly.
  function getFullSyncList(enabledGroups: string[]): string[] {
    const enabled = new Set(enabledGroups);
    const addonArchives = modGroups
      .filter((g) => enabled.has(g.name))
      .flatMap((g) =>
        (g.addonFiles ?? [])
          .map((f) => f.archiveName)
          .filter((n): n is string => !!n),
      );
    return [...new Set([...enabledGroups, ...addonArchives])];
  }
  let brokenModsMap: Record<string, string> = {};
  let noWorldGenSet: Set<string> = new Set();
  let modUpdates: Record<string, ModUpdateInfo> = {};
  $: effectiveModUpdates =
    $incognitoMode && !$wizardScreenshotMode ? DUMMY_MOD_UPDATES : modUpdates;
  $: updatableGroups = effectiveModGroups.filter(
    (g) => effectiveModUpdates[g.name] && g.sourceUrl,
  );
  $: enabledModCount = effectiveModGroups.filter((g) =>
    effectiveProfileMods.includes(g.name),
  ).length;

  // Nexus version strings often already include a leading "v" (e.g. "v2.2") -
  // strip it so we don't double it up when we prepend our own "v".
  function stripVersionPrefix(version: string): string {
    return version.replace(/^v/i, "");
  }

  async function loadModUpdates(force = false) {
    if (!force) {
      const shared = get(modUpdatesStore);
      if (shared.lastCheckedAt) {
        // Startup (or a recent pass) already checked: reuse it.
        modUpdates = { ...shared.updates };
        return;
      }
    }
    try {
      modUpdates = { ...(await checkModUpdatesOnce()) };
      modUpdatesStore.setUpdates(modUpdates);
    } catch {
      // non-fatal - badges just won't show this pass
    }
  }
  let showBrokenModal = false;
  let brokenModalModName = "";
  let brokenModalModLabel = "";
  let modSearch = "";
  let modSourceFilter: "all" | "nexus" | "modio" = "all";
  let modsForActiveProfile: string[] = [];
  let showAddModModal = false;
  let unregisterTourActions: (() => void) | null = null;
  let autoSubmitEntries: Array<{
    url: string;
    replacing: string | null;
    displayName?: string;
    /** Pre-selected Nexus file IDs resolved upstream (userscript). */
    fileIds?: number[];
    /** When true, backend won't open a duplicate browser download tab. */
    skipBrowserOpen?: boolean;
    /** When true (and >1 file), extras become add-ons of the first file. */
    linkAsAddons?: boolean;
  }> = [];
  let prevDoneCounter = $addModpackPanelStore.doneCounter;
  $: if ($addModpackPanelStore.doneCounter !== prevDoneCounter) {
    prevDoneCounter = $addModpackPanelStore.doneCounter;
    void refresh();
  }
  let prevModInstalledCounter = $addModpackPanelStore.modInstalledCounter;
  $: if (
    $addModpackPanelStore.modInstalledCounter !== prevModInstalledCounter
  ) {
    prevModInstalledCounter = $addModpackPanelStore.modInstalledCounter;
    void refreshModList();
  }
  let confirmModal: {
    isVisible: boolean;
    title: string;
    message: string;
    detail: string;
    confirmLabel: string;
    danger?: boolean;
    onConfirm: () => void;
  } = {
    isVisible: false,
    title: "",
    message: "",
    detail: "",
    confirmLabel: "Confirm",
    onConfirm: () => {},
  };
  let profiles: Profile[] = [];
  let selectedProfile = "Default";
  let activeProfileName: string | null = null;
  let allInstalledGroupNames = new Set<string>();
  let pendingIncludeNewModsForActiveProfile = false;
  let hasGamePath = false;
  let linkOnLaunchOnly = false;
  let showUe4ssLaunchOptionBanner = false;
  let ue4ssLaunchOptionSaving = false;
  const UE4SS_LAUNCH_OPTION = 'WINEDLLOVERRIDES="dwmapi=n,b" %command%';

  async function copyUe4ssLaunchOption() {
    await navigator.clipboard.writeText(UE4SS_LAUNCH_OPTION);
    toastStore.success("Copied launch option to clipboard");
  }

  function dismissUe4ssLaunchOptionBanner() {
    ue4ssBannerDismissed.set(true);
    showUe4ssLaunchOptionBanner = false;
  }

  async function autoSetUe4ssLaunchOption() {
    ue4ssLaunchOptionSaving = true;
    try {
      const result = await setUe4ssLaunchOption();
      if (result.filesUpdated > 0) {
        toastStore.success(
          `Launch option set in ${result.filesUpdated} Steam config file${result.filesUpdated === 1 ? "" : "s"} - restart Steam to apply it`,
        );
      } else {
        toastStore.success("Launch option already set");
      }
      showUe4ssLaunchOptionBanner = false;
      ue4ssBannerDismissed.set(true);
    } catch (error) {
      toastStore.error(`Could not set launch option: ${error}`);
    } finally {
      ue4ssLaunchOptionSaving = false;
    }
  }
  let isApplyingProfile = false;
  let expandedGroups: Record<string, boolean> = {};
  // In incognito/screenshot mode the first dummy mod (Mission Pack Vol. 1,
  // which carries add-ons including worldgen data) starts expanded so
  // screenshots show the expanded view with add-ons.
  $: if ($incognitoMode && !expandedGroups["Mission_Pack_Vol1"]) {
    expandedGroups = { ...expandedGroups, Mission_Pack_Vol1: true };
  }
  let isDraggingOver = false;
  let isProcessingFiles = false;
  const pendingFileQueue: Array<{
    path: string;
    fileName: string;
    queueId: string;
  }> = [];
  let editingGroup: string | null = null;
  let editInputValue = "";
  let editingUrlGroup: string | null = null;
  let editUrlInputValue = "";
  let showCollectionPickerModal = false;
  let collectionPickerModName = "";
  let collectionPickerModLabel = "";
  let activeCollectionNames: string[] = [];
  let activeProfileCollections: Record<string, string[]> = {};
  let activeProfileCollectionColors: Record<string, string> = {};

  let showTagPickerModal = false;
  let tagPickerModName = "";
  let tagPickerModLabel = "";
  let activeProfileTags: Record<string, string[]> = {};
  let allTagNames: string[] = [];
  let activeTagFilters = new Set<string>();
  let activeCollectionFilters = new Set<string>();
  let selectedMods = new Set<string>();
  let showBulkCollectionModal = false;
  let showBulkTagModal = false;
  let showScrollTop = false;
  let scrollContainer: HTMLElement | null = null;
  let modListScrollEl: HTMLElement | null = null;
  const SCROLL_TOP_THRESHOLD = 300;

  function updateScrollTopVisibility() {
    showScrollTop =
      !!scrollContainer && scrollContainer.scrollTop > SCROLL_TOP_THRESHOLD;
  }

  function scrollToTop() {
    scrollContainer?.scrollTo({ top: 0, behavior: "smooth" });
  }

  function extractModIoInputFromDroppedText(raw: string): string | null {
    const candidates = raw
      .split(/\r?\n/)
      .map((entry) => entry.trim())
      .filter((entry) => entry.length > 0 && !entry.startsWith("#"));

    for (const candidate of candidates) {
      if (
        candidate.includes("mod.io/") ||
        /\/m\/[A-Za-z0-9_-]+/.test(candidate)
      ) {
        return candidate;
      }
    }

    return null;
  }

  function getModSource(sourceUrl?: string): "nexus" | "modio" | null {
    if (!sourceUrl) return null;
    if (sourceUrl.includes("nexusmods.com")) return "nexus";
    if (sourceUrl.includes("mod.io")) return "modio";
    return null;
  }

  // Filtering logic for modGroups
  // Filter out add-on files that are tracked as standalone mods

  $: effectiveModGroups = $wizardScreenshotMode
    ? []
    : $incognitoMode
      ? DUMMY_MOD_GROUPS
      : modGroups;
  $: effectiveProfileMods =
    $incognitoMode && !$wizardScreenshotMode
      ? DUMMY_PROFILE_MODS
      : modsForActiveProfile;
  $: effectiveCollections =
    $incognitoMode && !$wizardScreenshotMode
      ? DUMMY_COLLECTIONS
      : activeProfileCollections;
  $: effectiveTags =
    $incognitoMode && !$wizardScreenshotMode ? DUMMY_TAGS : activeProfileTags;
  $: effectiveCollectionNames =
    $incognitoMode && !$wizardScreenshotMode
      ? Object.keys(DUMMY_COLLECTIONS)
      : activeCollectionNames;
  $: effectiveTagNames =
    $incognitoMode && !$wizardScreenshotMode
      ? Object.keys(DUMMY_TAGS).sort((a, b) => a.localeCompare(b))
      : allTagNames;
  $: effectiveCollectionColors =
    $incognitoMode && !$wizardScreenshotMode
      ? DUMMY_COLLECTION_COLORS
      : activeProfileCollectionColors;
  $: effectiveBrokenMods =
    $incognitoMode && !$wizardScreenshotMode
      ? DUMMY_BROKEN_MODS
      : brokenModsMap;
  // Screenshots should show the broken indicator, so the filter reads as on
  // there instead of hiding the dummy broken mod.
  $: showBrokenEffective = $incognitoMode ? true : $showBroken;

  $: filteredModGroups = effectiveModGroups
    .filter((group) => {
      const search = modSearch.trim().toLowerCase();
      const name = group.name.toLowerCase();
      const displayName = (group.displayName || "").toLowerCase();
      const matchesSearch =
        !search || name.includes(search) || displayName.includes(search);
      const source = getModSource(group.sourceUrl);
      const matchesSource =
        modSourceFilter === "all" || source === modSourceFilter;
      const matchesTags =
        activeTagFilters.size === 0 ||
        (modToTagsMap[group.name] ?? []).some((t) => activeTagFilters.has(t));
      const matchesCollections =
        activeCollectionFilters.size === 0 ||
        (modToCollectionsMap[group.name] ?? []).some((c) =>
          activeCollectionFilters.has(c),
        );
      const isBroken = effectiveBrokenMods[group.name] !== undefined;
      const matchesBroken = showBrokenEffective || !isBroken;
      return (
        matchesSearch &&
        matchesSource &&
        matchesTags &&
        matchesCollections &&
        matchesBroken
      );
    })
    .sort((a, b) => {
      const labelA = (a.displayName || a.name).toLowerCase();
      const labelB = (b.displayName || b.name).toLowerCase();
      switch ($modSortOrder) {
        case "alpha-asc":
          return labelA.localeCompare(labelB);
        case "alpha-desc":
          return labelB.localeCompare(labelA);
        case "date-asc":
          return (a.installedAt ?? 0) - (b.installedAt ?? 0);
        case "date-desc":
          return (b.installedAt ?? 0) - (a.installedAt ?? 0);
        case "files-desc": {
          const aCount = a.files.length + (a.addonFiles?.length ?? 0);
          const bCount = b.files.length + (b.addonFiles?.length ?? 0);
          if (bCount !== aCount) return bCount - aCount;
          return labelA.localeCompare(labelB);
        }
        case "files-asc": {
          const aCount = a.files.length + (a.addonFiles?.length ?? 0);
          const bCount = b.files.length + (b.addonFiles?.length ?? 0);
          if (aCount !== bCount) return aCount - bCount;
          return labelA.localeCompare(labelB);
        }
        case "missing-sav-first": {
          const aNeeds = missingSavMapMods.has(a.name) ? 0 : 1;
          const bNeeds = missingSavMapMods.has(b.name) ? 0 : 1;
          if (aNeeds !== bNeeds) return aNeeds - bNeeds;
          return labelA.localeCompare(labelB);
        }
      }
    });

  $: modToCollectionsMap = Object.entries(effectiveCollections).reduce(
    (acc, [colName, mods]) => {
      for (const mod of mods) {
        (acc[mod] ??= []).push(colName);
      }
      return acc;
    },
    {} as Record<string, string[]>,
  );

  $: modToTagsMap = Object.entries(effectiveTags).reduce(
    (acc, [tagName, mods]) => {
      for (const mod of mods) {
        (acc[mod] ??= []).push(tagName);
      }
      return acc;
    },
    {} as Record<string, string[]>,
  );

  $: missingSavMapMods = new Set(
    effectiveModGroups
      .filter((group) => {
        if (noWorldGenSet.has(group.name)) return false;
        const tags = modToTagsMap[group.name] ?? [];
        if (!tags.some(isMapTag)) return false;
        const allFiles = [...group.files, ...(group.addonFiles ?? [])];
        return !allFiles.some((f) => f.name.toLowerCase().endsWith(".sav"));
      })
      .map((g) => g.name),
  );

  $: bulkCurrentCollections = effectiveCollectionNames.filter(
    (col) =>
      selectedMods.size > 0 &&
      [...selectedMods].every((m) =>
        (effectiveCollections[col] ?? []).includes(m),
      ),
  );

  $: bulkPartialCollections = effectiveCollectionNames.filter((col) => {
    const mods = effectiveCollections[col] ?? [];
    return (
      [...selectedMods].some((m) => mods.includes(m)) &&
      !bulkCurrentCollections.includes(col)
    );
  });

  $: bulkCurrentTags = effectiveTagNames.filter(
    (tag) =>
      selectedMods.size > 0 &&
      [...selectedMods].every((m) => (effectiveTags[tag] ?? []).includes(m)),
  );

  $: bulkPartialTags = effectiveTagNames.filter((tag) => {
    const mods = effectiveTags[tag] ?? [];
    return (
      [...selectedMods].some((m) => mods.includes(m)) &&
      !bulkCurrentTags.includes(tag)
    );
  });

  // Remove mods from selection when they're filtered out of view
  $: {
    const visible = new Set(filteredModGroups.map((g) => g.name));
    for (const m of selectedMods) if (!visible.has(m)) selectedMods.delete(m);
    selectedMods = selectedMods;
  }

  async function handleModIoLinkDrop(input: string) {
    try {
      if (activeProfileName) {
        pendingIncludeNewModsForActiveProfile = true;
      }
      const result = await addModIoMod(input);
      toastStore.success(`Installed ${result.name}`);
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to add mod from link: ${String(error)}`);
    }
  }

  function handleWindowDragOver(event: DragEvent) {
    const transfer = event.dataTransfer;
    if (!transfer) {
      return;
    }

    const hasFiles = transfer.types.includes("Files");
    const hasText =
      transfer.types.includes("text/uri-list") ||
      transfer.types.includes("text/plain");
    if (hasFiles || hasText) {
      isDraggingOver = true;
    }
  }

  async function handleWindowDrop(event: DragEvent) {
    const transfer = event.dataTransfer;
    isDraggingOver = false;

    if (!transfer) {
      return;
    }

    const uriList = transfer.getData("text/uri-list");
    const plainText = transfer.getData("text/plain");
    const droppedInput = extractModIoInputFromDroppedText(
      `${uriList}\n${plainText}`,
    );
    if (droppedInput) {
      await handleModIoLinkDrop(droppedInput);
    }
  }

  function handleWindowDragLeave() {
    isDraggingOver = false;
  }

  // Action to auto-focus input
  function focus(node: HTMLElement) {
    node.focus();
    return {};
  }

  // Display helper: tag keys stay lowercase internally, but render upper-first.
  function formatTagName(tag: string): string {
    return tag.length > 0 ? tag[0].toUpperCase() + tag.slice(1) : tag;
  }

  const DEFAULT_PROFILE_NAME = "Default";

  async function ensureDefaultProfile(
    profileList: Profile[],
  ): Promise<Profile[]> {
    const hasDefault = profileList.some(
      (profile) => profile.name === DEFAULT_PROFILE_NAME,
    );
    if (hasDefault) {
      return profileList;
    }
    return profileList;
  }

  function sortModGroups(list: InstalledModGroup[]): InstalledModGroup[] {
    return [...list].sort((a, b) => {
      const aHasUrl = a.sourceUrl ? 1 : 0;
      const bHasUrl = b.sourceUrl ? 1 : 0;
      if (aHasUrl !== bHasUrl) return aHasUrl - bHasUrl;
      const aName = (a.displayName || a.name).toLowerCase();
      const bName = (b.displayName || b.name).toLowerCase();
      return aName.localeCompare(bName);
    });
  }

  async function refreshModList() {
    if (get(wizardScreenshotMode)) return;
    try {
      const groups = await getInstalledModGroups();
      allInstalledGroupNames = new Set(groups.map((g) => g.name));
      modGroups = sortModGroups(groups);
      expandedGroups = Object.fromEntries(
        modGroups.map((group) => [
          group.name,
          expandedGroups[group.name] ?? false,
        ]),
      );
    } catch {
      // silently fail - full refresh() at end will catch it
    }
  }

  async function refresh() {
    if (get(wizardScreenshotMode)) return;
    try {
      const [groups, config, profileList, map, broken, noWorldGen] =
        await Promise.all([
          getInstalledModGroups(),
          getConfig(),
          listProfiles().catch(() => []),
          getAddonMap(),
          getBrokenMods().catch(() => ({}) as Record<string, string>),
          getNoWorldGenMods().catch(() => [] as string[]),
        ]);
      brokenModsMap = broken;
      noWorldGenSet = new Set(noWorldGen);

      await clearNoWorldGenForSavMods(groups);

      const previousGroupNames = new Set(allInstalledGroupNames);
      allInstalledGroupNames = new Set(groups.map((group) => group.name));

      activeProfileName = config.active_profile?.trim()
        ? config.active_profile
        : null;

      // Load installed mods from the active profile
      modsForActiveProfile = [];
      if (activeProfileName) {
        const activeProfile = await getProfile(activeProfileName);
        if (activeProfile) {
          modsForActiveProfile = [...activeProfile.installed_mod_names];
          activeProfileCollections = activeProfile.collections ?? {};
          activeProfileCollectionColors = activeProfile.collection_colors ?? {};
          activeCollectionNames = Object.keys(activeProfileCollections);
          activeProfileTags = activeProfile.tags ?? {};
          allTagNames = Object.keys(activeProfileTags).sort((a, b) =>
            a.localeCompare(b),
          );
        } else {
          activeCollectionNames = [];
          activeProfileTags = {};
          allTagNames = [];
        }
      } else {
        activeCollectionNames = [];
        activeProfileTags = {};
        allTagNames = [];
      }

      if (activeProfileName && pendingIncludeNewModsForActiveProfile) {
        const newlyInstalled = groups
          .map((group) => group.name)
          .filter((name) => !previousGroupNames.has(name));

        if (newlyInstalled.length > 0) {
          modsForActiveProfile = Array.from(
            new Set([...modsForActiveProfile, ...newlyInstalled]),
          );
          // Persist to the active profile
          const activeProfile = await getProfile(activeProfileName);
          if (activeProfile) {
            await saveProfile(
              activeProfileName,
              activeProfile.description,
              modsForActiveProfile,
            );
          }
        }
        pendingIncludeNewModsForActiveProfile = false;
      }

      // Update add-on map
      addonMap = map;

      // Backend already filters addon groups and populates addonFiles on parents
      modGroups = sortModGroups(groups);
      hasGamePath = config.game_path != null;
      linkOnLaunchOnly = config.link_on_launch_only;
      showUe4ssLaunchOptionBanner = false;
      if (
        hasGamePath &&
        config.game_path &&
        navigator.userAgent.includes("Linux") &&
        !get(ue4ssBannerDismissed)
      ) {
        const ue4ssPresent = await fileExists(
          `${config.game_path}/ReadyOrNot/Binaries/Win64/ue4ss/UE4SS.dll`,
        ).catch(() => false);
        if (ue4ssPresent) {
          // Hide the banner when Steam already launches the game with the
          // dwmapi override (set here or by hand) - no action needed.
          const status = await ue4ssLaunchOptionStatus().catch(() => null);
          showUe4ssLaunchOptionBanner = status?.alreadySet !== true;
        }
      }
      profiles = await ensureDefaultProfile(profileList);
      expandedGroups = Object.fromEntries(
        modGroups.map((group) => [
          group.name,
          expandedGroups[group.name] ?? false,
        ]),
      );

      if (!profiles.some((profile) => profile.name === selectedProfile)) {
        selectedProfile = DEFAULT_PROFILE_NAME;
      }
      if (
        activeProfileName &&
        profiles.some((profile) => profile.name === activeProfileName)
      ) {
        selectedProfile = activeProfileName;
      }
    } catch (error) {
      const msg = String(error);
      // Expected on first run behind the setup wizard - game path not set yet.
      if (/game path.*not configured/i.test(msg)) {
        modGroups = [];
        hasGamePath = false;
        return;
      }
      toastStore.error(`Failed to load mods: ${msg}`);
    }
  }

  function groupHasSav(
    group: InstalledModGroup & { addonFiles?: InstalledModFile[] },
  ): boolean {
    const allFiles = [...group.files, ...(group.addonFiles ?? [])];
    return allFiles.some((f) => f.name.toLowerCase().endsWith(".sav"));
  }

  async function clearNoWorldGenForSavMods(
    groups: (InstalledModGroup & { addonFiles?: InstalledModFile[] })[],
  ): Promise<void> {
    const exemptWithSav = groups.filter(
      (g) => noWorldGenSet.has(g.name) && groupHasSav(g),
    );
    if (exemptWithSav.length === 0) return;
    await Promise.all(
      exemptWithSav.map((g) => clearModNoWorldGen(g.name).catch(() => {})),
    );
    noWorldGenSet = new Set(await getNoWorldGenMods().catch(() => []));
  }

  async function persistActiveProfileEnabledGroups(enabledGroups: string[]) {
    if (!activeProfileName) {
      return;
    }
    try {
      const activeProfile = await getProfile(activeProfileName);
      if (activeProfile) {
        await saveProfile(
          activeProfileName,
          activeProfile.description,
          enabledGroups,
        );
      }
    } catch (error) {
      console.error("Failed to persist enabled groups:", error);
      toastStore.error(`Failed to save profile state: ${String(error)}`);
    }
  }

  async function handleProfileChange() {
    if (!selectedProfile) return;
    try {
      isApplyingProfile = true;
      clearSelection();
      const profile = await applyProfile(selectedProfile);

      await refresh();

      if (hasGamePath && !linkOnLaunchOnly) {
        const enabledGroups = [...profile.installed_mod_names];
        await syncModLinks(getFullSyncList(enabledGroups));
      }

      toastStore.success(`Applied profile: ${selectedProfile}`);
    } catch (error) {
      toastStore.error(`Failed to apply profile: ${String(error)}`);
    } finally {
      isApplyingProfile = false;
    }
  }

  function toggleGroup(name: string) {
    expandedGroups[name] = !expandedGroups[name];
  }

  function toggleModSelection(name: string) {
    if (selectedMods.has(name)) selectedMods.delete(name);
    else selectedMods.add(name);
    selectedMods = selectedMods;
  }

  function clearSelection() {
    selectedMods = new Set();
  }

  async function toggleGroupState(name: string) {
    if (!activeProfileName) {
      return;
    }

    try {
      // Get current profile
      const activeProfile = await getProfile(activeProfileName);
      if (!activeProfile) {
        return;
      }

      // Toggle membership in profile's installed_mod_names
      const currentMods = new Set(activeProfile.installed_mod_names);
      const group = modGroups.find((g) => g.name === name);
      const addOns = group?.addonFiles || [];

      if (currentMods.has(name)) {
        currentMods.delete(name);
      } else {
        currentMods.add(name);
      }

      const enabledGroups = Array.from(currentMods);

      // Persist the update
      await persistActiveProfileEnabledGroups(enabledGroups);
      modsForActiveProfile = enabledGroups;

      // Sync game links - includes addon archives for all enabled mods.
      // Skipped when link-on-launch-only is on: toggles stay staging-only.
      if (hasGamePath && !linkOnLaunchOnly) {
        await syncModLinks(getFullSyncList(enabledGroups));
      }
    } catch (error) {
      toastStore.error(`Failed to update active mods: ${String(error)}`);
    }
  }

  function openCollectionPicker(modName: string, modLabel: string) {
    if (!activeProfileName) {
      toastStore.error("Select an active profile first.");
      return;
    }

    collectionPickerModName = modName;
    collectionPickerModLabel = modLabel;
    showCollectionPickerModal = true;
  }

  async function handleCollectionToggle(
    event: CustomEvent<{ itemName: string }>,
  ) {
    const name = event.detail.itemName;
    const modName = collectionPickerModName;
    const currentCols = modToCollectionsMap[modName] ?? [];
    try {
      if (currentCols.includes(name)) {
        await removeModFromCollection(name, modName);
      } else {
        await addModToCollection(name, modName);
      }
      window.dispatchEvent(new CustomEvent("ron:collections-changed"));
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to update collection: ${String(error)}`);
    }
  }

  async function handleCollectionCreate(
    event: CustomEvent<{ itemName: string }>,
  ) {
    const name = event.detail.itemName;
    const modName = collectionPickerModName;
    const modLabel = collectionPickerModLabel;
    try {
      await createCollection(name, [modName]);
      toastStore.success(`Created "${name}" and added ${modLabel || modName}.`);
      window.dispatchEvent(new CustomEvent("ron:collections-changed"));
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to create collection: ${String(error)}`);
    }
  }

  function openTagPicker(modName: string, modLabel: string) {
    if (!activeProfileName) {
      toastStore.error("Select an active profile first.");
      return;
    }
    tagPickerModName = modName;
    tagPickerModLabel = modLabel;
    showTagPickerModal = true;
  }

  async function toggleModTag(modName: string, tag: string) {
    const currentTags = modToTagsMap[modName] ?? [];
    const newTags = currentTags.includes(tag)
      ? currentTags.filter((t) => t !== tag)
      : [...currentTags, tag];
    try {
      await setModTags(modName, newTags);
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to update tags: ${String(error)}`);
    }
  }

  function handleTagToggle(event: CustomEvent<{ itemName: string }>) {
    return toggleModTag(tagPickerModName, event.detail.itemName);
  }

  async function handleTagCreate(event: CustomEvent<{ itemName: string }>) {
    const tag = event.detail.itemName;
    const modName = tagPickerModName;
    const currentTags = modToTagsMap[modName] ?? [];
    try {
      await setModTags(modName, [...new Set([...currentTags, tag])]);
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to update tags: ${String(error)}`);
    }
  }

  async function handleTagDelete(event: CustomEvent<{ itemName: string }>) {
    try {
      await deleteTag(event.detail.itemName);
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to delete tag: ${String(error)}`);
    }
  }

  async function handleBulkCollectionToggle(
    event: CustomEvent<{ itemName: string }>,
  ) {
    const col = event.detail.itemName;
    const inCol = activeProfileCollections[col] ?? [];
    const allHave = [...selectedMods].every((m) => inCol.includes(m));
    try {
      for (const mod of selectedMods) {
        if (allHave) await removeModFromCollection(col, mod);
        else if (!inCol.includes(mod)) await addModToCollection(col, mod);
      }
      window.dispatchEvent(new CustomEvent("ron:collections-changed"));
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to update collection: ${String(error)}`);
    }
  }

  async function handleBulkCollectionCreate(
    event: CustomEvent<{ itemName: string }>,
  ) {
    const name = event.detail.itemName;
    try {
      await createCollection(name, [...selectedMods]);
      toastStore.success(
        `Created "${name}" and added ${selectedMods.size} mod${selectedMods.size === 1 ? "" : "s"}.`,
      );
      window.dispatchEvent(new CustomEvent("ron:collections-changed"));
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to create collection: ${String(error)}`);
    }
  }

  async function toggleBulkModTag(tag: string) {
    const allHave = [...selectedMods].every((m) =>
      (effectiveTags[tag] ?? []).includes(m),
    );
    try {
      for (const mod of selectedMods) {
        const cur = modToTagsMap[mod] ?? [];
        await setModTags(
          mod,
          allHave ? cur.filter((t) => t !== tag) : [...new Set([...cur, tag])],
        );
      }
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to update tags: ${String(error)}`);
    }
  }

  async function handleBulkTagToggle(event: CustomEvent<{ itemName: string }>) {
    await toggleBulkModTag(event.detail.itemName);
  }

  async function handleBulkTagCreate(event: CustomEvent<{ itemName: string }>) {
    const tag = event.detail.itemName;
    try {
      for (const mod of selectedMods) {
        const cur = modToTagsMap[mod] ?? [];
        await setModTags(mod, [...new Set([...cur, tag])]);
      }
      toastStore.success(
        `Created tag "${tag}" and applied to ${selectedMods.size} mod${selectedMods.size === 1 ? "" : "s"}.`,
      );
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to create tag: ${String(error)}`);
    }
  }

  /// Shared tail for the uninstall paths: refresh, re-sync, and report what the
  /// backend actually did (it may have kept the files for another profile).
  async function reportUninstallOutcome(
    label: string,
    outcome: UninstallOutcome,
  ): Promise<void> {
    const described = describeUninstallOutcome(label, outcome);
    if (described.kind === "success") {
      toastStore.success(described.message);
    } else {
      toastStore.warning(described.message);
    }
    await refresh();
    if (hasGamePath && !linkOnLaunchOnly) {
      await syncModLinks(getFullSyncList(modsForActiveProfile));
    }
  }

  async function handleUninstallMod(filename: string) {
    try {
      const outcome = await uninstallMod(filename, true);
      await reportUninstallOutcome(filename, outcome);
    } catch (error) {
      toastStore.error(`Failed to uninstall: ${String(error)}`);
    }
  }

  async function handleUninstallArchive(group: InstalledModGroup) {
    const label = group.displayName ?? group.name;
    const isNamed = !!group.displayName;
    const target = uninstallTargetFor(group);
    if (!target) {
      toastStore.error(`Nothing to remove for ${label}`);
      return;
    }
    // Say up front when other profiles will lose the mod too.
    const otherProfiles = await modUsedByProfiles(target).catch(() => []);
    confirmModal = {
      isVisible: true,
      title: "Uninstall mod?",
      message: `Are you sure you want to uninstall <strong>${escapeHtml(label)}</strong>? This cannot be undone.${escapeHtml(
        uninstallProfileWarning(otherProfiles),
      )}`,
      detail: isNamed ? group.name : "",
      confirmLabel: "Uninstall",
      danger: true,
      onConfirm: async () => {
        try {
          // removeFromAllProfiles: the user asked for the mod to go, so the
          // backend must not keep the files because another profile has it.
          const outcome = group.managedByManifest
            ? await uninstallArchive(target, true)
            : await uninstallMod(target, true);
          await reportUninstallOutcome(label, outcome);
        } catch (error) {
          toastStore.error(`Failed to uninstall ${label}: ${String(error)}`);
        }
      },
    };
  }

  async function handleUninstallAll() {
    confirmModal = {
      isVisible: true,
      title: "Uninstall all mods?",
      message:
        "This will permanently remove all installed mods. This cannot be undone.",
      confirmLabel: "Uninstall All",
      detail: "",
      danger: true,
      onConfirm: async () => {
        try {
          await uninstallMods();
          toastStore.success("Uninstalled all mods");
          modsForActiveProfile = [];
          await refresh();
          if (hasGamePath && !linkOnLaunchOnly) {
            await syncModLinks([]);
          }
        } catch (error) {
          toastStore.error(`Failed to uninstall all mods: ${String(error)}`);
        }
      },
    };
  }

  async function handleRefreshMetadataSelection(modName: string) {
    const targets = selectedMods.size > 0 ? [...selectedMods] : [modName];
    try {
      const result = await refreshModMetadata(targets);
      const tone = result.failed > 0 ? "error" : "success";
      toastStore[tone](
        `Metadata refresh: checked ${result.checked}, refreshed ${result.refreshed}, skipped ${result.skipped}, failed ${result.failed}`,
      );
      await refresh();
    } catch (error) {
      toastStore.error(`Failed to refresh metadata: ${String(error)}`);
    }
  }

  function handleUpdateAll() {
    // Skip mods already queued/running so double-clicking Update All (or clicking it
    // while a per-mod update is still in flight) doesn't enqueue the same mod twice.
    const activeInputs = new Set(
      $modAddQueueStore.items
        .filter((item) => item.status === "queued" || item.status === "running")
        .map((item) => item.input),
    );
    const pending = updatableGroups.filter(
      (g) => !activeInputs.has(g.sourceUrl ?? ""),
    );
    const count = pending.length;
    if (count === 0) return;
    confirmModal = {
      isVisible: true,
      title: `Update ${count} mod${count === 1 ? "" : "s"}?`,
      message: `This will download and install the latest version of ${count} mod${count === 1 ? "" : "s"} with an available update.`,
      confirmLabel: "Update All",
      detail: "",
      onConfirm: async () => {
        autoSubmitEntries = pending.map((g) => ({
          url: g.sourceUrl ?? "",
          replacing: g.name,
          displayName: g.displayName ?? g.name,
        }));
        showAddModModal = true;
      },
    };
  }

  async function handleUninstallSelected() {
    const count = selectedMods.size;
    confirmModal = {
      isVisible: true,
      title: `Uninstall ${count} mod${count === 1 ? "" : "s"}?`,
      message: `Are you sure you want to uninstall ${count} selected mod${count === 1 ? "" : "s"}? This cannot be undone.`,
      confirmLabel: "Uninstall",
      detail: "",
      danger: true,
      onConfirm: async () => {
        try {
          let removed = 0;
          let keptFiles = 0;
          for (const modName of selectedMods) {
            const group = modGroups.find((g) => g.name === modName);
            if (!group) continue;
            const target = uninstallTargetFor(group);
            if (!target) continue;
            const outcome = group.managedByManifest
              ? await uninstallArchive(target, true)
              : await uninstallMod(target, true);
            if (outcome.filesRemoved) removed += 1;
            else keptFiles += 1;
          }
          if (keptFiles > 0) {
            toastStore.warning(
              `Removed ${removed} mod${removed === 1 ? "" : "s"}; files kept for ${keptFiles} that another profile still enables.`,
            );
          } else {
            toastStore.success(
              `Uninstalled ${count} mod${count === 1 ? "" : "s"}`,
            );
          }
          clearSelection();
          await refresh();
          if (hasGamePath && !linkOnLaunchOnly) {
            await syncModLinks(getFullSyncList(modsForActiveProfile));
          }
        } catch (error) {
          toastStore.error(`Failed to uninstall: ${String(error)}`);
        }
      },
    };
  }

  async function handleToggleAll() {
    if (!activeProfileName) {
      return;
    }

    const modSet = new Set(modsForActiveProfile);
    const allEnabled =
      modGroups.length > 0 &&
      modGroups.every((group) => modSet.has(group.name));
    const enabledGroups = allEnabled ? [] : modGroups.map((g) => g.name);

    try {
      await persistActiveProfileEnabledGroups(enabledGroups);
      modsForActiveProfile = enabledGroups;
      if (hasGamePath && !linkOnLaunchOnly) {
        await syncModLinks(getFullSyncList(enabledGroups));
      }
      toastStore.success(allEnabled ? "Disabled all mods" : "Enabled all mods");
    } catch (error) {
      toastStore.error(`Failed to update mods: ${String(error)}`);
    }
  }

  function startEditingName(group: InstalledModGroup) {
    editingGroup = group.name;
    editInputValue = group.displayName || group.name;
  }

  function cancelEditingName() {
    editingGroup = null;
    editInputValue = "";
  }

  async function saveEditedName(group: InstalledModGroup) {
    const trimmed = editInputValue.trim();
    if (trimmed && trimmed !== group.name) {
      try {
        await updateModDisplayName(group.name, trimmed);
        await refresh();
        // Resort after name update to reflect new order immediately
        modGroups = sortModGroups(modGroups);
        toastStore.success("Updated mod name");
      } catch (error) {
        toastStore.error(`Failed to update name: ${String(error)}`);
      }
    }
    cancelEditingName();
  }

  function handleNameKeydown(event: KeyboardEvent, group: InstalledModGroup) {
    if (event.key === "Enter") {
      void saveEditedName(group);
    } else if (event.key === "Escape") {
      cancelEditingName();
    }
  }

  function startEditingSourceUrl(group: InstalledModGroup) {
    editingUrlGroup = group.name;
    editUrlInputValue = group.sourceUrl || "";
  }

  function cancelEditingSourceUrl() {
    editingUrlGroup = null;
    editUrlInputValue = "";
  }

  // Right-click menu for a mod row, opened at the cursor. Tags collapse into
  // a "Manage tags" flyout so long tag lists stay out of the top level.
  let modContextMenu: CustomMenu;
  let modContextMenuItems: MenuItem[] = [];

  function openModContextMenu(group: InstalledModGroup, event: MouseEvent) {
    const label = group.displayName || group.name;
    modContextMenuItems = [
      {
        id: "refresh",
        label: "Refresh metadata",
        action: () => handleRefreshMetadataSelection(group.name),
      },
      {
        id: "collections",
        label: "Manage collections",
        action: () => openCollectionPicker(group.name, label),
      },
      { id: "div-tags", divider: true },
      {
        id: "tags",
        label: "Manage tags",
        children: [
          ...effectiveTagNames.map((tag) => ({
            id: `tag-${tag}`,
            label: formatTagName(tag),
            check:
              selectedMods.size > 0
                ? [...selectedMods].every((m) =>
                    (effectiveTags[tag] ?? []).includes(m),
                  )
                : (modToTagsMap[group.name] ?? []).includes(tag),
            action: () =>
              selectedMods.size > 0
                ? toggleBulkModTag(tag)
                : toggleModTag(group.name, tag),
          })),
          ...(effectiveTagNames.length
            ? [{ id: "div-tag-new", divider: true } as MenuItem]
            : []),
          {
            id: "new-tag",
            label: "New tag…",
            action: () =>
              selectedMods.size > 0
                ? (showBulkTagModal = true)
                : openTagPicker(group.name, label),
          },
        ],
      },
      { id: "div-meta", divider: true },
      {
        id: "broken",
        label:
          effectiveBrokenMods[group.name] !== undefined
            ? "Edit broken note"
            : "Mark as broken",
        action: () => {
          brokenModalModName = group.name;
          brokenModalModLabel = label;
          showBrokenModal = true;
        },
      },
      {
        id: "addons",
        label: "Manage add-ons",
        action: () => openAddOnsModal(group.name),
      },
      {
        id: "link",
        label: group.sourceUrl ? "Edit link" : "Add link",
        action: () => {
          expandedGroups[group.name] = true;
          startEditingSourceUrl(group);
        },
      },
    ];
    modContextMenu.openMenu({
      cursor: { x: event.clientX, y: event.clientY },
    });
  }

  // Clean mod source URLs before saving: strip query string and fragment for Nexus/Mod.io
  function cleanModSourceUrl(url: string): string {
    try {
      const u = new URL(url);
      // Only clean for known hosts
      if (
        u.hostname.includes("nexusmods.com") ||
        u.hostname.includes("mod.io")
      ) {
        u.hash = "";
        u.search = "";
        return u.toString();
      }
      return url;
    } catch {
      return url;
    }
  }

  async function saveSourceUrl(group: InstalledModGroup) {
    let trimmed = editUrlInputValue.trim();
    if (trimmed) {
      try {
        new URL(trimmed);
      } catch {
        toastStore.error("Source URL must be a valid URL");
        return;
      }
      trimmed = cleanModSourceUrl(trimmed);
    }

    try {
      await updateModSourceUrl(group.name, trimmed);

      await refresh();
      toastStore.success("Updated source URL");
      cancelEditingSourceUrl();
    } catch (error) {
      toastStore.error(`Failed to update source URL: ${String(error)}`);
    }
  }

  function handleSourceUrlKeydown(
    event: KeyboardEvent,
    group: InstalledModGroup,
  ) {
    if (event.key === "Enter") {
      void saveSourceUrl(group);
    } else if (event.key === "Escape") {
      cancelEditingSourceUrl();
    }
  }

  async function openInstalledFile(path: string, exists: boolean) {
    if (!exists) {
      toastStore.error("File is missing on disk.");
      return;
    }

    try {
      await revealInFileManager(path);
    } catch (error) {
      toastStore.error(`Failed to open file location: ${String(error)}`);
    }
  }

  async function handleFileDrop(paths: string[]) {
    console.log("Tauri file drop received:", paths);

    if (activeProfileName) {
      pendingIncludeNewModsForActiveProfile = true;
    }

    // Enqueue all dropped files - totalQueued accumulates correctly across drops
    for (const filePath of paths) {
      const fileName = filePath.split(/[\\/]/).pop() || filePath;
      pendingFileQueue.push({
        path: filePath,
        fileName,
        queueId: modAddQueueStore.enqueue(fileName),
      });
    }

    // Single worker loop - if already running, the new items will be picked up naturally
    if (isProcessingFiles) return;

    isProcessingFiles = true;
    try {
      while (pendingFileQueue.length > 0) {
        const entry = pendingFileQueue.shift()!;
        console.log("Installing file:", entry.path);
        try {
          let selectedPaks: string[] | undefined;
          let selectedUe4ssMods: string[] | undefined;
          const ext = entry.path.split(".").pop()?.toLowerCase() ?? "";
          if (ext === "zip" || ext === "rar" || ext === "7z") {
            try {
              const paks = await getArchivePakFiles(entry.path);
              if (paks.length > 1) {
                modAddQueueStore.markRunning(
                  entry.queueId,
                  "Select PAK files to install...",
                );
                importLogStore.setWaitingForInput(entry.queueId);
                const selected = await requestPakSelection(
                  entry.fileName,
                  paks,
                );
                importLogStore.clearWaitingForInput(entry.queueId);
                if (selected === null) {
                  modAddQueueStore.markError(entry.queueId, "Cancelled");
                  continue;
                }
                selectedPaks = selected;
              }
            } catch {
              // fall through - install all
            }
            try {
              const ue4ssMods = await getArchiveUe4ssMods(entry.path);
              if (ue4ssMods.length > 1) {
                modAddQueueStore.markRunning(
                  entry.queueId,
                  "Select UE4SS mods to install...",
                );
                importLogStore.setWaitingForInput(entry.queueId);
                const selected = await requestUe4ssModSelection(
                  entry.fileName,
                  ue4ssMods,
                );
                importLogStore.clearWaitingForInput(entry.queueId);
                if (selected === null) {
                  modAddQueueStore.markError(entry.queueId, "Cancelled");
                  continue;
                }
                selectedUe4ssMods = selected;
              }
            } catch {
              // fall through - install all
            }
          }
          modAddQueueStore.markRunning(
            entry.queueId,
            `Installing ${entry.fileName}...`,
          );
          await installLocalMod(
            entry.path,
            selectedPaks,
            null,
            selectedUe4ssMods,
          );
          modAddQueueStore.markDone(
            entry.queueId,
            `Installed ${entry.fileName}`,
          );
          toastStore.success(`Successfully installed: ${entry.fileName}`);
          addModpackPanelStore.notifyModInstalled();
          console.log("Installation successful:", entry.fileName);
        } catch (error) {
          const message = `Failed to install ${entry.fileName}: ${String(error)}`;
          modAddQueueStore.markError(entry.queueId, message);
          toastStore.error(message);
          console.error("Installation failed:", error);
        }
      }
    } finally {
      isProcessingFiles = false;
      await refresh();
    }
  }

  async function handleModAdded() {
    if (activeProfileName) {
      pendingIncludeNewModsForActiveProfile = true;
    }
    await refresh();
  }

  onMount(() => {
    console.log("Mods page mounted, setting up event listeners");
    void refresh();
    void loadModUpdates();

    // The tour drives a couple of page operations through the registry rather
    // than reaching into page state.
    unregisterTourActions = registerTourActions("mods", {
      "open-add-mod": () => {
        showAddModModal = true;
      },
      "close-add-mod": () => {
        showAddModModal = false;
        autoSubmitEntries = [];
      },
    });

    scrollContainer = modListScrollEl;
    if (scrollContainer) {
      scrollContainer.addEventListener("scroll", updateScrollTopVisibility, {
        passive: true,
      });
      updateScrollTopVisibility();
    }

    const unsubPending = pendingInstall.subscribe((entry) => {
      if (entry) {
        pendingInstall.set(null);
        autoSubmitEntries = [
          {
            url: entry.url,
            replacing: null,
            fileIds: entry.fileIds,
            skipBrowserOpen: entry.skipBrowserOpen ?? false,
            linkAsAddons: entry.linkAsAddons,
          },
        ];
        showAddModModal = true;
      }
    });

    const handleAppFocus = () => {
      void refresh();
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        void refresh();
      }
    };
    const handleMetadataRefreshed = () => {
      void refresh();
      void loadModUpdates(true);
    };
    const handleTagsChanged = async () => {
      if (!activeProfileName) return;
      try {
        const tags = await getTags();
        activeProfileTags = tags;
        allTagNames = Object.keys(tags).sort((a, b) => a.localeCompare(b));
      } catch {
        // non-fatal
      }
    };
    // Startup background check may land after this page mounted: pick up
    // the shared result so badges appear without a second backend call.
    const handleModUpdatesChecked = () => {
      modUpdates = { ...get(modUpdatesStore).updates };
    };

    window.addEventListener("focus", handleAppFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    window.addEventListener("ron:metadata-refreshed", handleMetadataRefreshed);
    window.addEventListener("ron:tags-changed", handleTagsChanged);
    window.addEventListener("ron:mod-updates-checked", handleModUpdatesChecked);
    // Header and Profiles page apply a profile without remounting this page,
    // so reload the enabled list live. Without this the toggles keep showing
    // the previous profile until restart/focus.
    const handleProfileChanged = () => {
      void refresh();
    };
    window.addEventListener("ron:profile-changed", handleProfileChanged);

    let unlistenFreeDownload: (() => void) | null = null;
    void listen<{
      prettyName: string | null;
      fileName: string;
      modUrl: string;
      waitId?: number | null;
    }>("nexus_free_download_waiting", (event) => {
      manualDownloadStore.add({
        ...event.payload,
        waitId: event.payload.waitId ?? null,
      });
    }).then((fn) => {
      unlistenFreeDownload = fn;
    });

    let unlistenFreeDownloadComplete: (() => void) | null = null;
    void listen<{ fileName: string }>(
      "nexus_free_download_complete",
      (event) => {
        manualDownloadStore.remove(event.payload.fileName);
      },
    ).then((fn) => {
      unlistenFreeDownloadComplete = fn;
    });

    const appWindow = getCurrentWindow();
    let unlistenDragDrop: (() => void) | null = null;

    // Use Tauri 2.0's onDragDropEvent API
    console.log("Setting up onDragDropEvent listener...");
    void appWindow
      .onDragDropEvent((event) => {
        console.log("onDragDropEvent fired:", event);

        if (event.payload.type === "over") {
          console.log("Drag over");
          isDraggingOver = true;
        } else if (event.payload.type === "drop") {
          console.log("File dropped!", event.payload);
          isDraggingOver = false;
          if ("paths" in event.payload && Array.isArray(event.payload.paths)) {
            console.log("Extracted paths:", event.payload.paths);
            void handleFileDrop(event.payload.paths);
          }
        } else if (event.payload.type === "leave") {
          console.log("Drag leave");
          isDraggingOver = false;
        }
      })
      .then((fn) => {
        console.log("onDragDropEvent listener registered");
        unlistenDragDrop = fn;
      });

    return () => {
      console.log("Cleaning up mods page listeners");
      unregisterTourActions?.();
      scrollContainer?.removeEventListener("scroll", updateScrollTopVisibility);
      unsubPending();
      window.removeEventListener("focus", handleAppFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      window.removeEventListener(
        "ron:metadata-refreshed",
        handleMetadataRefreshed,
      );
      window.removeEventListener("ron:tags-changed", handleTagsChanged);
      window.removeEventListener(
        "ron:mod-updates-checked",
        handleModUpdatesChecked,
      );
      window.removeEventListener("ron:profile-changed", handleProfileChanged);
      if (unlistenDragDrop) {
        unlistenDragDrop();
      }

      if (unlistenFreeDownload) {
        unlistenFreeDownload();
      }
      if (unlistenFreeDownloadComplete) {
        unlistenFreeDownloadComplete();
      }
    };
  });
</script>

<svelte:window
  on:dragover|preventDefault={handleWindowDragOver}
  on:drop|preventDefault={handleWindowDrop}
  on:dragleave={handleWindowDragLeave}
/>

<AddModModal
  isVisible={showAddModModal}
  {autoSubmitEntries}
  on:close={() => {
    showAddModModal = false;
    autoSubmitEntries = [];
  }}
  on:modAdded={handleModAdded}
/>

<ConfirmModal
  bind:isVisible={confirmModal.isVisible}
  title={confirmModal.title}
  message={confirmModal.message}
  detail={confirmModal.detail}
  confirmLabel={confirmModal.confirmLabel}
  danger={confirmModal.danger}
  onConfirm={confirmModal.onConfirm}
/>

<CustomMenu
  bind:this={modContextMenu}
  items={modContextMenuItems}
  width={248}
/>

<ItemPickerModal
  isVisible={showCollectionPickerModal}
  modLabel={collectionPickerModLabel || collectionPickerModName}
  allItems={effectiveCollectionNames}
  currentItems={modToCollectionsMap[collectionPickerModName] ?? []}
  title="Collections"
  ItemIcon={Library}
  accentColorVar="--clr-primary-300"
  searchPlaceholder="Search collections or type new name"
  createButtonText={(n) => `Create "${n}" and add mod`}
  allowDelete={false}
  noteText="To delete a collection, visit the Collections page."
  on:close={() => {
    showCollectionPickerModal = false;
    collectionPickerModName = "";
    collectionPickerModLabel = "";
  }}
  on:toggle={handleCollectionToggle}
  on:create={handleCollectionCreate}
/>

<ItemPickerModal
  isVisible={showTagPickerModal}
  modLabel={tagPickerModLabel || tagPickerModName}
  allItems={effectiveTagNames}
  currentItems={modToTagsMap[tagPickerModName] ?? []}
  title="Tags"
  ItemIcon={Tag}
  accentColorVar="--clr-success-300"
  searchPlaceholder="Search tags or type new name"
  createButtonText={(n) => `Create "${n}" and select`}
  allowDelete={true}
  on:close={() => {
    showTagPickerModal = false;
    tagPickerModName = "";
    tagPickerModLabel = "";
  }}
  on:toggle={handleTagToggle}
  on:create={handleTagCreate}
  on:deleteItem={handleTagDelete}
/>

<ItemPickerModal
  isVisible={showBulkCollectionModal}
  subtitle="{selectedMods.size} mod{selectedMods.size === 1
    ? ''
    : 's'} selected"
  modLabel=""
  allItems={effectiveCollectionNames}
  currentItems={bulkCurrentCollections}
  partialItems={bulkPartialCollections}
  title="Collections"
  ItemIcon={Library}
  accentColorVar="--clr-primary-300"
  searchPlaceholder="Search collections or type new name"
  createButtonText={(n) => `Create "${n}" and add to all selected mods`}
  allowDelete={false}
  noteText="To delete a collection, visit the Collections page."
  on:close={() => {
    showBulkCollectionModal = false;
  }}
  on:toggle={handleBulkCollectionToggle}
  on:create={handleBulkCollectionCreate}
/>

<ItemPickerModal
  isVisible={showBulkTagModal}
  subtitle="{selectedMods.size} mod{selectedMods.size === 1
    ? ''
    : 's'} selected"
  modLabel=""
  allItems={effectiveTagNames}
  currentItems={bulkCurrentTags}
  partialItems={bulkPartialTags}
  title="Tags"
  ItemIcon={Tag}
  accentColorVar="--clr-success-300"
  searchPlaceholder="Search tags or type new name"
  createButtonText={(n) => `Create "${n}" and apply to all selected mods`}
  allowDelete={true}
  on:close={() => {
    showBulkTagModal = false;
  }}
  on:toggle={handleBulkTagToggle}
  on:create={handleBulkTagCreate}
  on:deleteItem={handleTagDelete}
/>

{#if $pakSelectionStore}
  <PakFileSelectionModal
    archiveName={$pakSelectionStore.archiveName}
    paks={$pakSelectionStore.paks}
    on:select={(e) => {
      $pakSelectionStore?.resolve(e.detail.selected);
      pakSelectionStore.set(null);
    }}
    on:cancel={() => {
      $pakSelectionStore?.resolve(null);
      pakSelectionStore.set(null);
    }}
  />
{/if}

{#if $ue4ssModSelectionStore}
  <Ue4ssModSelectionModal
    archiveName={$ue4ssModSelectionStore.archiveName}
    mods={$ue4ssModSelectionStore.mods}
    on:select={(e) => {
      $ue4ssModSelectionStore?.resolve(e.detail.selected);
      ue4ssModSelectionStore.set(null);
    }}
    on:cancel={() => {
      $ue4ssModSelectionStore?.resolve(null);
      ue4ssModSelectionStore.set(null);
    }}
  />
{/if}

{#if $nexusFileSelectionStore}
  <NexusFileSelectionModal
    modName={$nexusFileSelectionStore.modName}
    files={$nexusFileSelectionStore.files}
    on:select={(e) => {
      $nexusFileSelectionStore?.resolve(e.detail);
      nexusFileSelectionStore.set(null);
    }}
    on:cancel={() => {
      $nexusFileSelectionStore?.resolve(null);
      nexusFileSelectionStore.set(null);
    }}
  />
{/if}

{#if $manualDownloadStore.pendingFiles.length > 0 && !$manualDownloadStore.dismissed}
  <NexusFreeDownloadModal
    downloads={$manualDownloadStore.pendingFiles}
    pickerActive={$nexusFileSelectionStore !== null ||
      $pakSelectionStore !== null ||
      $ue4ssModSelectionStore !== null}
    on:close={() => manualDownloadStore.dismiss()}
    on:addmore={() => {
      manualDownloadStore.dismiss();
      autoSubmitEntries = [];
      showAddModModal = true;
    }}
  />
{/if}

<div class="flex h-full min-h-0 flex-col">
  <!-- Filter Controls -->
  <div class="flex flex-col sm:flex-row gap-2 mb-4 items-center">
    <input
      class="input flex-1 min-w-0"
      type="text"
      placeholder="Search mods by name..."
      bind:value={modSearch}
      style="max-width: 320px;"
    />
    <CustomSelect
      bind:value={modSourceFilter}
      ariaLabel="Filter by source"
      width={140}
      options={[
        { value: "all", label: "All Sources" },
        { value: "modio", label: "Mod.io" },
        { value: "nexus", label: "Nexus" },
      ]}
    />
    <CustomSelect
      bind:value={$modSortOrder}
      ariaLabel="Sort order"
      width={150}
      options={[
        { value: "alpha-asc", label: "A → Z" },
        { value: "alpha-desc", label: "Z → A" },
        { value: "date-desc", label: "Newest First" },
        { value: "date-asc", label: "Oldest First" },
        { value: "files-desc", label: "Most Files First" },
        { value: "files-asc", label: "Fewest Files First" },
        { value: "missing-sav-first", label: "Missing World Gen" },
      ]}
    />
    <button
      on:click={() => ($showBroken = !$showBroken)}
      class="broken-filter-btn"
      class:active={showBrokenEffective}
      title={showBrokenEffective
        ? "Broken mods visible - click to hide"
        : "Broken mods hidden - click to show"}
    >
      <span class="custom-select-value">
        {showBrokenEffective ? "Showing broken" : "Show broken"}
      </span>
      <WrenchOff size={13} />
    </button>
  </div>

  {#if effectiveTagNames.length > 0}
    <div class="flex flex-wrap items-center gap-1.5 mb-3">
      <span
        style="color: var(--clr-text-secondary);"
        class="text-xs flex items-center gap-1 mr-1"
      >
        <Tag size={12} />
        Filter by tag:
      </span>
      {#each effectiveTagNames as tagName (tagName)}
        <button
          on:click={() => {
            if (activeTagFilters.has(tagName)) {
              activeTagFilters.delete(tagName);
            } else {
              activeTagFilters.add(tagName);
            }
            activeTagFilters = activeTagFilters;
          }}
          style={activeTagFilters.has(tagName)
            ? "background: color-mix(in srgb, var(--clr-success-300) 20%, transparent); border-color: var(--clr-success-300); color: var(--clr-success-300);"
            : "border-color: var(--adw-border-color); color: var(--clr-text-secondary);"}
          class="inline-flex items-center gap-1 rounded-none border px-2 py-0.5 text-xs cursor-pointer"
        >
          <Tag size={10} />
          {formatTagName(tagName)}
        </button>
      {/each}
      {#if activeTagFilters.size > 0}
        <button
          on:click={() => {
            activeTagFilters = new Set();
          }}
          style="color: var(--clr-text-secondary);"
          class="text-xs underline ml-1 cursor-pointer"
        >
          Clear
        </button>
      {/if}
    </div>
  {/if}

  {#if effectiveCollectionNames.length > 0}
    <div class="flex flex-wrap items-center gap-1.5 mb-3">
      <span
        style="color: var(--clr-text-secondary);"
        class="text-xs flex items-center gap-1 mr-1"
      >
        <Layers size={12} />
        Filter by collection:
      </span>
      {#each effectiveCollectionNames as col (col)}
        {@const colColor =
          effectiveCollectionColors[col] ?? "var(--clr-accent-300)"}
        <button
          on:click={() => {
            if (activeCollectionFilters.has(col)) {
              activeCollectionFilters.delete(col);
            } else {
              activeCollectionFilters.add(col);
            }
            activeCollectionFilters = activeCollectionFilters;
          }}
          style={activeCollectionFilters.has(col)
            ? `background: color-mix(in srgb, ${colColor} 20%, transparent); border-color: ${colColor}; color: ${colColor};`
            : "border-color: var(--adw-border-color); color: var(--clr-text-secondary);"}
          class="inline-flex items-center gap-1 rounded-none border px-2 py-0.5 text-xs cursor-pointer"
        >
          <Layers size={10} />
          {col}
        </button>
      {/each}
      {#if activeCollectionFilters.size > 0}
        <button
          on:click={() => {
            activeCollectionFilters = new Set();
          }}
          style="color: var(--clr-text-secondary);"
          class="text-xs underline ml-1 cursor-pointer"
        >
          Clear
        </button>
      {/if}
    </div>
  {/if}

  {#if showUe4ssLaunchOptionBanner}
    <div
      role="alert"
      style="background: var(--clr-surface); border-color: var(--clr-danger-300);"
      class="border rounded-none p-3 mb-4 flex items-start gap-3"
    >
      <AlertTriangle
        size={18}
        style="color: var(--clr-danger-300); flex-shrink: 0; margin-top: 2px;"
      />
      <div class="flex-1 min-w-0">
        <div style="color: var(--clr-text);" class="text-sm font-semibold">
          UE4SS needs a Steam launch option on Linux
        </div>
        <div style="color: var(--clr-text-secondary);" class="text-xs mt-1">
          Proton loads its own dwmapi.dll, so UE4SS mods won't load until Ready
          or Not launches with this option. Set it automatically (Steam must be
          closed), or copy it into Steam → Properties → General → Launch Options
          yourself:
        </div>
        <code
          style="background: var(--adw-border-color); color: var(--clr-text);"
          class="block mt-2 rounded-none px-2 py-1 text-xs overflow-x-auto"
        >
          {UE4SS_LAUNCH_OPTION}
        </code>
      </div>
      <div class="flex items-center gap-2 flex-shrink-0">
        <button
          on:click={autoSetUe4ssLaunchOption}
          class="btn btn-sm btn-primary"
          title="Write the launch option into Steam's config automatically (close Steam first)"
          disabled={ue4ssLaunchOptionSaving}
        >
          {ue4ssLaunchOptionSaving ? "Setting…" : "Set automatically"}
        </button>
        <button
          on:click={copyUe4ssLaunchOption}
          class="btn btn-sm"
          title="Copy launch option"
        >
          <Copy size={14} class="inline mr-1" />
          Copy
        </button>
        <button
          on:click={dismissUe4ssLaunchOptionBanner}
          class="btn btn-sm"
          title="Dismiss"
        >
          <X size={14} class="inline" />
        </button>
      </div>
    </div>
  {/if}

  <!-- Tactical Mod List -->
  <div
    role="region"
    aria-label="Mod list with drag and drop support"
    style="background: var(--clr-surface); border-color: {isDraggingOver
      ? 'var(--clr-primary-300)'
      : 'var(--adw-border-color)'}; border-width: {isDraggingOver
      ? '2px'
      : '1px'};"
    class="flex min-h-0 flex-1 flex-col border rounded-none p-4 transition-all {isDraggingOver
      ? 'shadow-lg'
      : ''}"
  >
    <div class="flex items-center justify-between mb-4 gap-3">
      <h2 style="color: var(--clr-text);" class="text-lg font-semibold">
        Mods
      </h2>
      <div class="flex items-center gap-2">
        <button
          on:click={() => {
            showAddModModal = true;
          }}
          class="btn btn-sm btn-success"
          data-tour="mods-add-mod"
          title="Add Mod"
        >
          <Plus size={16} class="inline mr-1" />
          Add Mod
        </button>
        <button
          on:click={() => {
            addModpackPanelStore.open("add");
          }}
          class="btn btn-sm"
          title="Add Modpack"
        >
          <Globe size={16} class="inline mr-1" />
          Add Modpack
        </button>
        {#if updatableGroups.length > 0}
          <button
            class="btn btn-sm btn-primary"
            on:click={handleUpdateAll}
            title="Update every mod with an available update"
          >
            <ArrowUpCircle size={16} class="inline mr-1" />
            Update All ({updatableGroups.length})
          </button>
        {/if}
        <button
          class="btn btn-sm btn-primary"
          on:click={() => {
            void handleUninstallAll();
          }}
          disabled={modGroups.length === 0}
          title="Uninstall every installed mod"
        >
          <Trash2 size={16} class="inline mr-1" />
          Uninstall All
        </button>
      </div>
    </div>

    {#if filteredModGroups.length > 0}
      <div class="flex items-center gap-2 mb-2">
        <label class="ron-switch" title="Toggle all mods on/off">
          <input
            type="checkbox"
            checked={effectiveModGroups.length > 0 &&
              effectiveModGroups.every((g) =>
                effectiveProfileMods.includes(g.name),
              )}
            on:change={() => {
              void handleToggleAll();
            }}
            disabled={effectiveModGroups.length === 0 ||
              !activeProfileName ||
              $incognitoMode ||
              $wizardScreenshotMode}
          />
          <span class="ron-switch-track"></span>
        </label>
        <span style="color: var(--clr-text-secondary);" class="text-sm"
          >Toggle all - {enabledModCount}/{effectiveModGroups.length} enabled</span
        >
      </div>
    {/if}

    {#if selectedMods.size > 0}
      <div
        style="background: color-mix(in srgb, var(--clr-primary-300) 10%, var(--clr-surface-variant)); border-color: var(--clr-primary-300);"
        class="flex items-center gap-3 px-3 py-2 rounded-none border mb-2 text-sm"
      >
        <span style="color: var(--clr-text);" class="font-medium flex-1">
          {selectedMods.size} mod{selectedMods.size === 1 ? "" : "s"} selected
        </span>
        <button
          class="btn btn-sm btn-primary"
          on:click={() => {
            showBulkCollectionModal = true;
          }}
          disabled={!activeProfileName}
        >
          <Library size={14} class="inline mr-1" />
          Manage Collections
        </button>
        <button
          class="btn btn-sm btn-success"
          on:click={() => {
            showBulkTagModal = true;
          }}
          disabled={!activeProfileName}
        >
          <Tag size={14} class="inline mr-1" />
          Manage Tags
        </button>
        <button
          class="btn btn-sm btn-danger"
          on:click={() => {
            void handleUninstallSelected();
          }}
        >
          <Trash2 size={14} class="inline mr-1" />
          Uninstall
        </button>
        <button class="btn btn-sm" on:click={clearSelection}>Clear</button>
      </div>
    {/if}

    <div class="min-h-0 flex-1 overflow-y-auto" bind:this={modListScrollEl}>
      {#if filteredModGroups.length === 0}
        <p
          style="color: var(--clr-text-secondary);"
          class="text-sm text-center py-8"
        >
          {#if modGroups.length === 0}
            No installed mods yet. Click the + button below to add mods or drag
            and drop files here.
          {:else}
            No mods match your filter.
          {/if}
        </p>
      {:else}
        <ul class="space-y-2">
          {#each filteredModGroups as group (group.name)}
            <li
              style="background: var(--clr-surface-variant); border-color: var(--adw-border-color);"
              class="rounded-none border group/row"
              data-tour="mod-row"
              on:contextmenu|preventDefault={(e) => {
                openModContextMenu(group, e);
              }}
            >
              <div class="flex items-center justify-between px-3 py-2 gap-3">
                <input
                  type="checkbox"
                  class="mod-select-checkbox flex-shrink-0 cursor-pointer"
                  class:is-selection-active={selectedMods.size > 0}
                  style="accent-color: var(--clr-primary-300); width: 15px; height: 15px;"
                  checked={selectedMods.has(group.name)}
                  on:change|stopPropagation={() =>
                    toggleModSelection(group.name)}
                  aria-label="Select {group.displayName ?? group.name}"
                />
                <button
                  class="flex items-center gap-2 flex-1 min-w-0 text-left cursor-pointer"
                  on:click={() => toggleGroup(group.name)}
                  title={expandedGroups[group.name] ? "Collapse" : "Expand"}
                >
                  <span
                    style="color: var(--clr-text-secondary);"
                    class="text-xs w-4 text-center cursor-pointer"
                  >
                    {expandedGroups[group.name] ? "v" : ">"}
                  </span>
                  <div class="min-w-0">
                    {#if editingGroup === group.name}
                      <input
                        type="text"
                        bind:value={editInputValue}
                        on:blur={() => {
                          void saveEditedName(group);
                        }}
                        on:keydown={(e) => handleNameKeydown(e, group)}
                        class="text-sm font-medium px-1 py-0.5 rounded-none border"
                        style="color: var(--clr-text); background: var(--clr-surface); border-color: var(--clr-primary-300);"
                        use:focus
                      />
                    {:else}
                      <div class="group/name flex items-center gap-1.5">
                        <SourceIcon
                          source={getModSource(group.sourceUrl)}
                          size={16}
                        />
                        <p
                          style="color: var(--clr-text);"
                          class="text-sm font-medium truncate"
                        >
                          {group.displayName || group.name}
                        </p>
                        {#if group.sourceUrl}
                          <a
                            href={group.sourceUrl}
                            target="_blank"
                            rel="noopener noreferrer"
                            class="ml-1 flex items-center"
                            title="Open mod page in browser"
                            tabindex="-1"
                            style="color: var(--clr-link);"
                          >
                            <Globe size={15} />
                          </a>
                        {/if}
                        {#if missingSavMapMods.has(group.name)}
                          <span
                            title="No world generation data"
                            class="flex items-center"
                          >
                            <GlobeOff
                              size={14}
                              style="color: var(--clr-danger-300); flex-shrink: 0;"
                            />
                          </span>
                        {/if}
                        {#if effectiveBrokenMods[group.name] !== undefined}
                          <span
                            title={effectiveBrokenMods[group.name] ||
                              "Marked as broken"}
                            class="flex items-center"
                            style="color: var(--clr-danger-300);"
                          >
                            <WrenchOff size={14} style="flex-shrink: 0;" />
                          </span>
                        {/if}
                        {#if group.hasOverrideFiles && !group.isUe4ssMod}
                          <span
                            title="Contains game file overrides"
                            class="flex items-center"
                          >
                            <Shield
                              size={14}
                              style="color: #f59e0b; flex-shrink: 0;"
                            />
                          </span>
                        {/if}
                        {#if group.isUe4ssMod}
                          <span
                            title="UE4SS script mod (Lua)"
                            class="flex items-center"
                          >
                            <Terminal
                              size={14}
                              style="color: #a78bfa; flex-shrink: 0;"
                            />
                          </span>
                        {/if}
                        {#if effectiveModUpdates[group.name] && group.sourceUrl}
                          <span
                            role="button"
                            tabindex="0"
                            data-tour="mod-update-badge"
                            title={`Update available${effectiveModUpdates[group.name].latestVersion ? `: ${effectiveModUpdates[group.name].currentVersion ?? "?"} -> ${effectiveModUpdates[group.name].latestVersion}` : ""}`}
                            class="flex items-center gap-0.5 cursor-pointer text-xs rounded-none px-1.5 border"
                            style="color: #f59e0b; border-color: #f59e0b;"
                            on:click|stopPropagation={() => {
                              autoSubmitEntries = [
                                {
                                  url: group.sourceUrl ?? "",
                                  replacing: group.name,
                                  displayName: group.displayName ?? group.name,
                                },
                              ];
                              showAddModModal = true;
                            }}
                            on:keydown={(e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                e.stopPropagation();
                                autoSubmitEntries = [
                                  {
                                    url: group.sourceUrl ?? "",
                                    replacing: group.name,
                                    displayName:
                                      group.displayName ?? group.name,
                                  },
                                ];
                                showAddModModal = true;
                              }
                            }}
                          >
                            <ArrowUpCircle size={12} style="flex-shrink: 0;" />
                            {effectiveModUpdates[group.name].latestVersion
                              ? `v${stripVersionPrefix(effectiveModUpdates[group.name].latestVersion ?? "")}`
                              : "Update"}
                          </span>
                        {/if}
                        <span
                          role="button"
                          tabindex="0"
                          on:click|stopPropagation={() =>
                            startEditingName(group)}
                          on:keydown={(e) => {
                            if (e.key === "Enter" || e.key === " ") {
                              e.preventDefault();
                              e.stopPropagation();
                              startEditingName(group);
                            }
                          }}
                          class="opacity-0 group-hover/name:opacity-100 transition-opacity cursor-pointer"
                          title="Edit display name"
                        >
                          <Pencil
                            size={14}
                            style="color: var(--clr-text-secondary);"
                          />
                        </span>
                      </div>
                    {/if}
                    <p
                      style="color: var(--clr-text-secondary);"
                      class="text-xs"
                    >
                      {group.files.length + (group.addonFiles?.length || 0)} installed
                      file{group.files.length +
                        (group.addonFiles?.length || 0) ===
                      1
                        ? ""
                        : "s"}
                      {#if group.totalSize}
                        <span class="mx-1">·</span><span
                          title={`${group.totalSize} bytes`}
                          >{formatBytes(group.totalSize)}</span
                        >
                      {/if}
                      {#if group.installedVersion}
                        <span class="mx-1">·</span><span
                          >v{stripVersionPrefix(group.installedVersion)}</span
                        >
                      {/if}
                      {#if group.addonFiles?.length}
                        <span style="color: var(--clr-primary-300);">
                          (+{group.addonFiles.length} add-on)</span
                        >
                      {/if}
                      {#if group.installedAt}
                        <span class="mx-1">·</span><span
                          title={new Date(
                            group.installedAt * 1000,
                          ).toLocaleString()}
                          >added {formatDistanceToNow(
                            new Date(group.installedAt * 1000),
                            { addSuffix: true },
                          )}</span
                        >
                      {/if}
                    </p>
                  </div>
                </button>

                <div class="flex items-center gap-2">
                  {#if (modToCollectionsMap[group.name] ?? []).length > 0 || (modToTagsMap[group.name] ?? []).length > 0}
                    <div class="flex items-center gap-1 flex-wrap">
                      {#each modToCollectionsMap[group.name] ?? [] as col (col)}
                        {@const colColor =
                          effectiveCollectionColors[col] ?? null}
                        {@const isColActive = activeCollectionFilters.has(col)}
                        <button
                          on:click|stopPropagation={() => {
                            if (isColActive) {
                              activeCollectionFilters.delete(col);
                            } else {
                              activeCollectionFilters.add(col);
                            }
                            activeCollectionFilters = activeCollectionFilters;
                          }}
                          style={colColor
                            ? `background: color-mix(in srgb, ${colColor} ${isColActive ? 20 : 12}%, transparent); border-color: color-mix(in srgb, ${colColor} ${isColActive ? 100 : 40}%, transparent); color: ${colColor};`
                            : "background: var(--clr-surface); border-color: var(--adw-border-color); color: var(--clr-text-secondary);"}
                          class="inline-flex items-center gap-1 rounded-none border px-1.5 py-0.5 text-xs leading-none cursor-pointer"
                          title="Filter by collection: {col}"
                        >
                          <Layers size={10} />
                          {col}
                        </button>
                      {/each}
                      {#each modToTagsMap[group.name] ?? [] as tag (tag)}
                        {@const isTagActive = activeTagFilters.has(tag)}
                        <button
                          on:click|stopPropagation={() => {
                            if (isTagActive) {
                              activeTagFilters.delete(tag);
                            } else {
                              activeTagFilters.add(tag);
                            }
                            activeTagFilters = activeTagFilters;
                          }}
                          style="background: color-mix(in srgb, var(--clr-success-300) {isTagActive
                            ? 20
                            : 12}%, transparent); border-color: color-mix(in srgb, var(--clr-success-300) {isTagActive
                            ? 100
                            : 40}%, transparent); color: var(--clr-success-300);"
                          class="inline-flex items-center gap-1 rounded-none border px-1.5 py-0.5 text-xs leading-none cursor-pointer"
                          title="Filter by tag: {formatTagName(tag)}"
                        >
                          <Tag size={10} />
                          {formatTagName(tag)}
                        </button>
                      {/each}
                    </div>
                  {/if}
                  <label
                    class="ron-switch"
                    data-tour="mod-row-toggle"
                    class:opacity-50={!!effectiveBrokenMods[group.name]}
                    title={effectiveBrokenMods[group.name] !== undefined
                      ? `Broken: ${effectiveBrokenMods[group.name] || "no note"}`
                      : `${effectiveProfileMods.includes(group.name) ? "Disable" : "Enable"} ${group.displayName ?? group.name}`}
                  >
                    <input
                      type="checkbox"
                      checked={effectiveProfileMods.includes(group.name)}
                      on:change={() => toggleGroupState(group.name)}
                      disabled={!activeProfileName ||
                        !!effectiveBrokenMods[group.name] ||
                        $incognitoMode ||
                        $wizardScreenshotMode}
                    />
                    <span class="ron-switch-track"></span>
                  </label>

                  <button
                    class="icon-btn-danger"
                    data-tour="mod-row-delete"
                    title={`Uninstall ${group.displayName ?? group.name}`}
                    on:click={() => {
                      void handleUninstallArchive(group);
                    }}
                  >
                    <Trash2 size={14} aria-hidden="true" />
                  </button>
                </div>
              </div>

              {#if expandedGroups[group.name]}
                <div
                  style="border-color: var(--adw-border-color);"
                  class="border-t px-3 py-2 space-y-1"
                >
                  <div class="flex items-center gap-2 text-xs mb-2">
                    <span
                      style="color: var(--clr-text-secondary);"
                      class="inline-flex items-center gap-1 flex-shrink-0"
                    >
                      <LinkIcon size={13} />
                      Source
                    </span>
                    {#if editingUrlGroup === group.name}
                      <input
                        type="url"
                        bind:value={editUrlInputValue}
                        on:keydown={(e) => handleSourceUrlKeydown(e, group)}
                        class="flex-1 min-w-0 text-xs px-2 py-1 rounded-none border"
                        style="color: var(--clr-text); background: var(--clr-surface); border-color: var(--clr-primary-300);"
                        placeholder="https://www.nexusmods.com/..."
                        use:focus
                      />
                      <button
                        class="btn primary btn-sm"
                        on:click={() => {
                          void saveSourceUrl(group);
                        }}
                      >
                        Save
                      </button>
                      <button
                        class="btn btn-sm"
                        on:click={cancelEditingSourceUrl}
                      >
                        Cancel
                      </button>
                    {:else}
                      <div class="flex items-center gap-2 flex-1 min-w-0">
                        {#if group.sourceUrl}
                          <a
                            href={group.sourceUrl}
                            target="_blank"
                            rel="noreferrer"
                            style="color: var(--clr-primary-300);"
                            class="truncate inline-flex items-center gap-1 flex-1 min-w-0"
                            title={group.sourceUrl}
                          >
                            <span class="truncate">{group.sourceUrl}</span>
                            <ExternalLink size={12} class="flex-shrink-0" />
                          </a>
                        {:else}
                          <span
                            style="color: var(--clr-text-secondary);"
                            class="truncate">No source URL saved</span
                          >
                        {/if}
                      </div>
                      <button
                        class="btn btn-sm flex-shrink-0"
                        on:click={() => startEditingSourceUrl(group)}
                        title="Edit source URL"
                      >
                        {group.sourceUrl ? "Edit Link" : "Add link"}
                      </button>
                      <button
                        class="btn btn-sm flex-shrink-0"
                        on:click={() => openAddOnsModal(group.name)}
                        title="Manage add-ons for this mod"
                      >
                        Manage Add-ons
                      </button>
                      {#if group.isUe4ssMod}
                        {@const ue4ssNames = ue4ssModFolderNames(group)}
                        {#each ue4ssNames as modFolder}
                          <button
                            class="btn btn-sm flex-shrink-0"
                            on:click={() => openUe4ssConfigModal(modFolder)}
                            title={`Edit config for UE4SS mod ${modFolder} (config.json / config.lua)`}
                          >
                            {ue4ssNames.length > 1
                              ? `Config: ${modFolder}`
                              : "Edit config"}
                          </button>
                        {/each}
                      {/if}
                    {/if}
                  </div>

                  {#if group.installedAt}
                    <div class="flex items-center gap-2 text-xs mb-2">
                      <span
                        style="color: var(--clr-text-secondary);"
                        class="inline-flex items-center gap-1 flex-shrink-0"
                      >
                        <Calendar size={13} />
                        Added
                      </span>
                      <span style="color: var(--clr-text-secondary);">
                        {new Date(group.installedAt * 1000).toLocaleString()}
                      </span>
                    </div>
                  {/if}

                  {#each group.files as file (file.path)}
                    <div
                      class="flex items-center justify-between gap-3 text-xs"
                    >
                      <button
                        style="color: var(--clr-text);"
                        class="truncate text-left hover:underline"
                        title={file.relativePath
                          ? `${file.relativePath}\n${file.path}`
                          : file.path}
                        on:click={() => {
                          void openInstalledFile(file.path, file.exists);
                        }}
                      >
                        {file.name}
                        {#if file.relativePath && file.relativePath !== file.name}
                          <span
                            style="color: var(--clr-text-secondary);"
                            class="ml-1.5"
                          >
                            {file.relativePath}
                          </span>
                        {/if}
                      </button>
                      <span
                        class="flex-shrink-0 inline-flex items-center gap-2"
                      >
                        <span
                          style="color: var(--clr-text-secondary);"
                          title={file.size != null
                            ? `${file.size} bytes`
                            : file.path}
                        >
                          {file.exists && file.size != null
                            ? formatBytes(file.size)
                            : "-"}
                        </span>
                        <span
                          style="color: {file.exists
                            ? 'var(--clr-success-300)'
                            : 'var(--clr-danger-300)'};"
                          title={file.path}
                        >
                          {file.exists ? "installed" : "missing"}
                        </span>
                      </span>
                    </div>
                  {/each}
                  {#if group.addonFiles?.length}
                    <div
                      class="mt-2 text-xs font-semibold"
                      style="color: var(--clr-primary-300);"
                    >
                      Add-ons:
                    </div>
                    {#each group.addonFiles as file (file.path)}
                      <div
                        class="flex items-center justify-between gap-3 text-xs"
                      >
                        <button
                          style="color: var(--clr-text);"
                          class="truncate text-left hover:underline"
                          title={file.relativePath
                            ? `${file.relativePath}\n${file.path}`
                            : file.path}
                          on:click={() => {
                            void openInstalledFile(file.path, file.exists);
                          }}
                        >
                          {file.name}
                          {#if file.relativePath && file.relativePath !== file.name}
                            <span
                              style="color: var(--clr-text-secondary);"
                              class="ml-1.5"
                            >
                              {file.relativePath}
                            </span>
                          {/if}
                        </button>
                        <span
                          class="flex-shrink-0 inline-flex items-center gap-2"
                        >
                          <span
                            style="color: var(--clr-text-secondary);"
                            title={file.size != null
                              ? `${file.size} bytes`
                              : file.path}
                          >
                            {file.exists && file.size != null
                              ? formatBytes(file.size)
                              : "-"}
                          </span>
                          <span
                            style="color: {file.exists
                              ? 'var(--clr-success-300)'
                              : 'var(--clr-danger-300)'};"
                            title={file.path}
                          >
                            {file.exists ? "installed" : "missing"}
                          </span>
                        </span>
                      </div>
                    {/each}
                  {/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <ManageAddOnsModal
      isVisible={showAddOnsModal}
      modName={selectedModName}
      displayName={modGroups.find((g) => g.name === selectedModName)
        ?.displayName || selectedModName}
      addOns={selectedAddOns}
      noWorldGen={noWorldGenSet.has(selectedModName)}
      on:close={closeAddOnsModal}
      on:addAddOns={handleAddAddOns}
      on:removeAddOn={handleRemoveAddOn}
      on:toggleNoWorldGen={async (e) => {
        try {
          if (e.detail.exempt) {
            await setModNoWorldGen(selectedModName);
          } else {
            await clearModNoWorldGen(selectedModName);
          }
          noWorldGenSet = new Set(await getNoWorldGenMods());
        } catch (err) {
          toastStore.error(
            `Failed to update world gen setting: ${String(err)}`,
          );
        }
      }}
    />

    <Ue4ssModConfigModal
      isVisible={showUe4ssConfigModal}
      modName={ue4ssConfigModName}
      displayName={ue4ssConfigModName}
      on:close={closeUe4ssConfigModal}
      on:saved={() => {
        refresh();
      }}
    />

    <BrokenModModal
      isVisible={showBrokenModal}
      modLabel={brokenModalModLabel}
      existingNote={effectiveBrokenMods[brokenModalModName] ?? ""}
      isAlreadyBroken={effectiveBrokenMods[brokenModalModName] !== undefined}
      on:close={() => (showBrokenModal = false)}
      on:save={async (e) => {
        try {
          await setModBroken(brokenModalModName, e.detail.note);
          showBrokenModal = false;
          await refresh();
        } catch (err) {
          toastStore.error(`Failed to mark mod as broken: ${String(err)}`);
        }
      }}
      on:clear={async () => {
        try {
          await clearModBroken(brokenModalModName);
          showBrokenModal = false;
          await refresh();
        } catch (err) {
          toastStore.error(`Failed to clear broken flag: ${String(err)}`);
        }
      }}
    />
  </div>
</div>

{#if showScrollTop}
  <button
    class="fixed right-6 z-[800] flex h-10 w-10 items-center justify-center rounded-none border shadow-lg transition-transform hover:scale-105 cursor-pointer"
    style="bottom: calc(2.25rem + 1rem); background: var(--clr-surface); border-color: var(--adw-border-color); color: var(--clr-text);"
    on:click={scrollToTop}
    aria-label="Scroll to top"
    title="Back to top"
  >
    <ArrowUp size={18} />
  </button>
{/if}
