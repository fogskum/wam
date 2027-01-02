import { open, save } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState, type FormEvent } from 'react';

const gameFlavors = [
  ['retail', 'Retail'],
  ['classic-era', 'Classic Era'],
  ['classic-progression', 'Classic Progression'],
  ['classic-tbc', 'Classic: Burning Crusade'],
  ['classic-wrath', 'Classic: Wrath'],
  ['classic-cataclysm', 'Classic: Cataclysm'],
  ['classic-mists', 'Classic: Mists of Pandaria'],
  ['forever', 'Forever'],
  ['ptr', 'PTR'],
  ['beta', 'Beta'],
] as const;

type GameFlavor = typeof gameFlavors[number][0];

function flavorLabel(flavor: GameFlavor) {
  return gameFlavors.find(([id]) => id === flavor)?.[1] ?? flavor;
}

function detectFlavor(path: string): GameFlavor {
  const components = path.toLowerCase().split(/[\\/]/).reverse();
  for (const component of components) {
    switch (component) {
      case '_retail_': return 'retail';
      case '_classic_era_': return 'classic-era';
      case '_classic_': return 'classic-progression';
      case '_classic_tbc_': return 'classic-tbc';
      case '_classic_wrath_': return 'classic-wrath';
      case '_classic_cata_': return 'classic-cataclysm';
      case '_classic_mists_': return 'classic-mists';
      case '_forever_':
      case '_camelot_': return 'forever';
      case '_ptr_':
      case '_xptr_':
      case '_classic_ptr_':
      case '_classic_era_ptr_': return 'ptr';
      case '_beta_':
      case '_classic_beta_': return 'beta';
    }
  }
  return 'retail';
}

function compatibility(flavors: GameFlavor[] | undefined, target: GameFlavor) {
  if (!flavors?.length) return 'unknown';
  return flavors.includes(target) ? 'compatible' : 'incompatible';
}

function releaseCompatibility(release: RemoteRelease, flavor: GameFlavor) {
  const reported = compatibility(release.compatibleFlavors, flavor);
  if (reported !== 'unknown') return reported;
  if (release.updateAssets?.some((asset) => compatibility(asset.compatibleFlavors, flavor) === 'compatible')) return 'compatible';
  return 'unknown';
}

function compatibleAssets(release: RemoteRelease, flavor: GameFlavor) {
  const assets = release.updateAssets ?? [];
  const matching = assets.filter((asset) => compatibility(asset.compatibleFlavors, flavor) === 'compatible');
  return matching.length ? matching : assets.filter((asset) => compatibility(asset.compatibleFlavors, flavor) === 'unknown');
}

interface Installation {
  id: string;
  name: string;
  addonsPath: string;
  flavor: GameFlavor;
  lastScannedAt: string | null;
}

interface AddonFolder {
  id: string;
  relativePath: string;
  status: 'adopted' | 'unmanaged' | 'missing';
  modules: TocModule[];
  newSincePreviousScan: boolean;
  providerRef: {
    provider: string;
    projectId: string;
    latestVersion: string | null;
    latestReleaseVersion?: number[] | null;
    lastCheckedAt: string | null;
    lastError: string | null;
  } | null;
  githubUpdate?: UpdateTarget | null;
  curseforgeUpdate?: UpdateTarget | null;
}

interface UpdateTarget {
  projectId: string | null;
  version: number[] | null;
  localName?: string;
  partOf?: string | null;
  inferred?: boolean;
}

function providerLabel(id: string) {
  if (id === 'github') return 'GitHub';
  if (id === 'curseforge') return 'CurseForge';
  return id;
}

interface AddonProvider {
  scanEnabled: boolean;
  id: string;
  name: string;
}

interface TocModule {
  relativePath: string;
  title: string | null;
  author: string | null;
  version: string | null;
  interfaceName: string | null;
  notes: string | null;
  warnings: string[];
}

interface ManagedPackage {
  id: string;
  installationId: string;
  name: string;
  enabled: boolean;
  sourceName: string | null;
  folders: string[];
  backupPath: string | null;
}

interface RemoteAddon {
  provider: string;
  id: string;
  name: string;
  summary: string;
  websiteUrl: string | null;
}

interface RemoteRelease {
  id: string;
  displayName: string;
  fileName: string;
  releaseType: string;
  gameVersions: string[];
  compatibleFlavors?: GameFlavor[];
  available: boolean;
  tagName?: string;
  githubVersion?: number[];
  curseforgeVersion?: number[];
  updateAssets?: { id: string; name: string; compatibleFlavors?: GameFlavor[] }[];
}

function updateTarget(addon: AddonFolder, provider: string) {
  if (provider === 'github') return addon.githubUpdate;
  if (provider === 'curseforge') return addon.curseforgeUpdate;
  return undefined;
}

function updateCandidates(addons: AddonFolder[], provider: string, projectId: string): AddonFolder[] {
  const candidates = addons.filter((addon) => addon.status !== 'missing' && updateTarget(addon, provider));
  let matched = candidates.filter((addon) => updateTarget(addon, provider)?.projectId === projectId);
  if (provider === 'github' && matched.length === 0) {
    const repository = projectId.split('/')[1];
    if (!repository) return [];
    matched = candidates.filter((addon) => {
      const target = updateTarget(addon, provider);
      return target?.projectId === null && !target.partOf && target.localName === repository;
    });
  }
  const roots = new Set(matched.map((addon) => updateTarget(addon, provider)?.localName ?? addon.relativePath.toLowerCase()));
  const companions = candidates.filter((addon) => {
    const target = updateTarget(addon, provider);
    return target?.projectId === null && target.partOf && roots.has(target.partOf);
  });
  return [...matched, ...companions];
}

function compareVersions(left: number[], right: number[]): number {
  for (let index = 0; index < Math.max(left.length, right.length); index++) {
    const difference = (left[index] ?? 0) - (right[index] ?? 0);
    if (difference !== 0) return difference;
  }
  return 0;
}

function compareReleaseVersion(targets: AddonFolder[], provider: string, remote: number[] | null | undefined) {
  if (!remote || targets.length === 0) return null;
  const versions = targets.flatMap((addon) => {
    const version = updateTarget(addon, provider)?.version;
    return version ? [version] : [];
  });
  if (versions.length !== targets.length) return null;
  const comparisons = versions.map((version) => compareVersions(version, remote));
  if (comparisons.some((comparison) => comparison > 0)) return 'older';
  if (comparisons.some((comparison) => comparison < 0)) return 'newer';
  return 'installed';
}

interface AddonOperation {
  id: string;
  installationId: string;
  packageId: string | null;
  operationType: string;
  status: string;
  summary: string;
  backupPath: string | null;
  startedAt: string;
  completedAt: string | null;
}

type InstallationNameForm =
  | { mode: 'add'; addonsPath: string }
  | { mode: 'rename'; installationId: string };

export default function App() {
  const [page, setPage] = useState<'addons' | 'discover' | 'providers' | 'activity'>('addons');
  const [installations, setInstallations] = useState<Installation[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [addons, setAddons] = useState<AddonFolder[]>([]);
  const [packages, setPackages] = useState<ManagedPackage[]>([]);
  const [operations, setOperations] = useState<AddonOperation[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [layout, setLayout] = useState<'grid' | 'list'>('grid');
  const [addonSearch, setAddonSearch] = useState('');
  const [nameForm, setNameForm] = useState<InstallationNameForm | null>(null);
  const [installationName, setInstallationName] = useState('');
  const [installationFlavor, setInstallationFlavor] = useState<GameFlavor>('retail');
  const [savingFlavor, setSavingFlavor] = useState(false);
  const [nameError, setNameError] = useState<{ message: string; invalidName: boolean } | null>(null);
  const [savingName, setSavingName] = useState(false);
  const [hasCurseForgeKey, setHasCurseForgeKey] = useState<boolean | null>(null);
  const [keyCheckError, setKeyCheckError] = useState<string | null>(null);
  const [curseForgeKey, setCurseForgeKey] = useState('');
  const [savingKey, setSavingKey] = useState(false);
  const [remoteQuery, setRemoteQuery] = useState('');
  const [remoteResults, setRemoteResults] = useState<RemoteAddon[]>([]);
  const [searchState, setSearchState] = useState<'idle' | 'loading' | 'loaded'>('idle');
  const [searchError, setSearchError] = useState<string | null>(null);
  const [selectedRemoteAddon, setSelectedRemoteAddon] = useState<RemoteAddon | null>(null);
  const [remoteReleases, setRemoteReleases] = useState<RemoteRelease[]>([]);
  const [releaseState, setReleaseState] = useState<'idle' | 'loading' | 'loaded'>('idle');
  const [releaseError, setReleaseError] = useState<string | null>(null);
  const [updating, setUpdating] = useState(false);
  const updateInProgress = useRef(false);
  const [updateResult, setUpdateResult] = useState<{ installationId: string; provider: string; projectId: string; message: string; failed: boolean } | null>(null);
  const [providers, setProviders] = useState<AddonProvider[]>([]);
  const [providerState, setProviderState] = useState<'loading' | 'loaded' | 'error'>('loading');
  const [providerError, setProviderError] = useState<string | null>(null);
  const [savingProviders, setSavingProviders] = useState(false);
  const [providerAnnouncement, setProviderAnnouncement] = useState('');
  const [scanning, setScanning] = useState(false);
  const [clearingProvider, setClearingProvider] = useState<string | null>(null);
  const [matchAnnouncement, setMatchAnnouncement] = useState('');
  const addButtonRef = useRef<HTMLButtonElement>(null);
  const renameButtonRef = useRef<HTMLButtonElement>(null);
  const rescanButtonRef = useRef<HTMLButtonElement>(null);
  const nameInputRef = useRef<HTMLInputElement>(null);
  const focusAfterClose = useRef<InstallationNameForm['mode'] | null>(null);
  const searchRequest = useRef(0);
  const releaseRequest = useRef(0);
  const keyCheckRequest = useRef(0);
  const selectedInstallation = useRef(selectedId);
  const scanInProgress = useRef(false);
  const pendingScans = useRef(new Map<string, boolean>());
  const inventoryRequest = useRef(0);
  const providerListRef = useRef<HTMLOListElement>(null);
  const providerFocus = useRef<{ id: string; direction: -1 | 1 } | null>(null);
  const selectedFlavor = installations.find((item) => item.id === selectedId)?.flavor ?? 'retail';
  const selectedProvider = selectedRemoteAddon?.provider.toLowerCase() ?? '';
  const updateTargets = selectedRemoteAddon ? updateCandidates(addons, selectedProvider, selectedRemoteAddon.id.toLowerCase()) : [];
  const inferredMatch = updateTargets.some((addon) => updateTarget(addon, selectedProvider)?.inferred);
  const installedVersions = updateTargets.flatMap((addon) => addon.modules.map((module) => module.version).filter(Boolean));
  const visibleUpdateResult = updateResult?.installationId === selectedId && updateResult.provider === selectedProvider && updateResult.projectId === selectedRemoteAddon?.id
    ? updateResult : null;

  function releaseComparison(release: RemoteRelease) {
    const remote = selectedProvider === 'github' ? release.githubVersion : release.curseforgeVersion;
    return selectedId && releaseCompatibility(release, selectedFlavor) !== 'incompatible' ? compareReleaseVersion(updateTargets, selectedProvider, remote) : null;
  }

  function canUpdateRelease(release: RemoteRelease) {
    return releaseComparison(release) === 'newer' && release.available && compatibleAssets(release, selectedFlavor).length > 0;
  }

  const availableUpdates = new Set(addons.filter((addon) => {
    const reference = addon.providerRef;
    if (addon.status === 'missing' || !reference?.latestReleaseVersion) return false;
    const targets = updateCandidates(addons, reference.provider, reference.projectId);
    return targets.some((target) => target.id === addon.id)
      && compareReleaseVersion(targets, reference.provider, reference.latestReleaseVersion) === 'newer';
  }).map((addon) => addon.id));

  const searchTerm = addonSearch.trim().toLowerCase();
  const filteredAddons = addons.filter((addon) => {
    if (!searchTerm) return true;
    return [
      addon.relativePath,
      addon.providerRef?.provider,
      ...addon.modules.flatMap((module) => [
        module.title,
        module.author,
        module.version,
        module.interfaceName,
        module.notes,
        module.relativePath,
      ]),
    ].some((value) => value?.toLowerCase().includes(searchTerm));
  }).sort((left, right) => Number(availableUpdates.has(right.id)) - Number(availableUpdates.has(left.id)));

  useEffect(() => {
    if (nameForm) {
      nameInputRef.current?.focus();
    } else if (!scanning && focusAfterClose.current) {
      (focusAfterClose.current === 'add' ? addButtonRef : renameButtonRef).current?.focus();
      focusAfterClose.current = null;
    }
  }, [nameForm, scanning]);

  useEffect(() => {
    if (nameError && !savingName) nameInputRef.current?.focus();
  }, [nameError, savingName]);

  useEffect(() => {
    if (savingProviders || !providerFocus.current) return;
    const { id, direction } = providerFocus.current;
    const row = Array.from(providerListRef.current?.children ?? [])
      .find((element) => element.getAttribute('data-provider') === id);
    const buttons = row?.querySelectorAll<HTMLButtonElement>('button');
    const preferred = buttons?.[direction === -1 ? 0 : 1];
    (preferred && !preferred.disabled ? preferred : Array.from(buttons ?? []).find((item) => !item.disabled))?.focus();
    providerFocus.current = null;
  }, [providers, savingProviders]);

  async function refreshInventory(installationId: string) {
    if (selectedInstallation.current !== installationId) return false;
    const requestId = ++inventoryRequest.current;
    const args = { installationId };
    const results = await Promise.allSettled([
      invoke<AddonFolder[]>('list_addons', args),
      invoke<ManagedPackage[]>('list_managed_packages', args),
      invoke<AddonOperation[]>('list_addon_operations', args),
    ] as const);
    if (requestId !== inventoryRequest.current || selectedInstallation.current !== installationId) return false;
    const [folders, managed, activity] = results;
    if (folders.status === 'fulfilled') setAddons(Array.isArray(folders.value) ? folders.value : []);
    if (managed.status === 'fulfilled') setPackages(Array.isArray(managed.value) ? managed.value : []);
    if (activity.status === 'fulfilled') setOperations(Array.isArray(activity.value) ? activity.value : []);
    for (const result of results) {
      if (result.status === 'rejected') setError(String(result.reason));
    }
    return folders.status === 'fulfilled';
  }

  async function scanInstallation(installationId: string, refreshLocal = true) {
    // Coalesce pending checks for the same installation, preserving any full rescan request.
    pendingScans.current.set(installationId, refreshLocal || pendingScans.current.get(installationId) === true);
    if (scanInProgress.current) return;
    scanInProgress.current = true;
    setScanning(true);
    setMatchAnnouncement('');
    try {
      for (const [id, local] of pendingScans.current) {
        pendingScans.current.delete(id);
        try {
          await invoke('scan_installation', local ? { installationId: id } : { installationId: id, refreshLocal: false });
        } catch (cause) {
          if (selectedInstallation.current === id && !pendingScans.current.has(id)) setError(String(cause));
        }
        await refreshInventory(id);
      }
    } finally {
      scanInProgress.current = false;
      setScanning(false);
    }
  }

  async function refreshAfterMutation(installationId: string) {
    // The local mutation already scanned the filesystem in the database transaction flow.
    const refresh = refreshInventory(installationId);
    void scanInstallation(installationId, false);
    await refresh;
  }

  async function rescan() {
    if (selectedId) {
      setError(null);
      await scanInstallation(selectedId);
    }
  }

  async function setProviderScanEnabled(providerId: string, enabled: boolean) {
    if (savingProviders) return;
    setSavingProviders(true);
    setProviderError(null);
    setProviderAnnouncement('');
    try {
      await invoke('set_provider_scan_enabled', { providerId, enabled });
      setProviders((current) => current.map((provider) =>
        provider.id === providerId ? { ...provider, scanEnabled: enabled } : provider
      ));
    } catch (cause) {
      setProviderError(String(cause));
    } finally {
      setSavingProviders(false);
    }
  }

  async function moveProvider(index: number, direction: -1 | 1) {
    if (savingProviders) return;
    const destination = index + direction;
    if (destination < 0 || destination >= providers.length) return;
    const reordered = [...providers];
    [reordered[index], reordered[destination]] = [reordered[destination], reordered[index]];
    setSavingProviders(true);
    providerFocus.current = { id: providers[index].id, direction };
    setProviderError(null);
    setProviderAnnouncement('');
    try {
      await invoke('set_provider_order', { providerIds: reordered.map((provider) => provider.id) });
      setProviders(reordered);
      setProviderAnnouncement(`${providers[index].name} moved to priority ${destination + 1}.`);
    } catch (cause) {
      setProviderError(String(cause));
    } finally {
      setSavingProviders(false);
    }
  }

  async function clearProvider(folderId: string) {
    if (!selectedId || clearingProvider) return;
    const installationId = selectedId;
    setClearingProvider(folderId);
    setError(null);
    try {
      await invoke('clear_addon_provider', { folderId });
      const refreshed = await refreshInventory(installationId);
      if (refreshed && selectedInstallation.current === installationId) {
        setMatchAnnouncement('Provider match cleared. Rescan to match using the current priority.');
        rescanButtonRef.current?.focus();
      }
    } catch (cause) {
      if (selectedInstallation.current === installationId) setError(String(cause));
    } finally {
      setClearingProvider(null);
    }
  }

  async function saveCurseForgeKey(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (savingKey || !curseForgeKey.trim()) return;
    keyCheckRequest.current += 1;
    setSavingKey(true);
    setKeyCheckError(null);
    try {
      await invoke('set_curseforge_api_key', { apiKey: curseForgeKey });
      setCurseForgeKey('');
      setHasCurseForgeKey(true);
    } catch (cause) {
      setKeyCheckError(String(cause));
    } finally {
      setSavingKey(false);
    }
  }

  async function searchRemoteAddons(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const query = remoteQuery.trim();
    if (!query) return;
    const requestId = ++searchRequest.current;
    releaseRequest.current += 1;
    setSearchState('loading');
    setSearchError(null);
    setRemoteResults([]);
    setSelectedRemoteAddon(null);
    setRemoteReleases([]);
    setReleaseState('idle');
    setReleaseError(null);
    try {
      const results = await invoke<RemoteAddon[]>('search_remote_addons', { query });
      if (requestId !== searchRequest.current) return;
      if (!Array.isArray(results)) throw new Error('Invalid search response.');
      setRemoteResults(results);
      setSearchState('loaded');
    } catch (cause) {
      if (requestId !== searchRequest.current) return;
      setSearchError(String(cause));
      setSearchState('loaded');
    }
  }

  async function selectRemoteAddon(addon: RemoteAddon) {
    setSelectedRemoteAddon(addon);
    setRemoteReleases([]);
    setReleaseError(null);
    setReleaseState('loading');
    const requestId = ++releaseRequest.current;
    try {
      const releases = await invoke<RemoteRelease[]>('list_remote_releases', {
        provider: addon.provider,
        addonId: addon.id,
      });
      if (requestId !== releaseRequest.current) return;
      if (!Array.isArray(releases)) throw new Error('Invalid release response.');
      setRemoteReleases(releases);
      setReleaseState('loaded');
    } catch (cause) {
      if (requestId !== releaseRequest.current) return;
      setReleaseError(String(cause));
      setReleaseState('loaded');
    }
  }

  function viewInstalledUpdate(addon: AddonFolder) {
    const reference = addon.providerRef;
    if (!reference) return;
    setPage('discover');
    void selectRemoteAddon({
      provider: reference.provider, id: reference.projectId,
      name: addon.modules[0]?.title ?? addon.relativePath, summary: '', websiteUrl: null,
    });
  }

  async function updateRemoteAddon(release: RemoteRelease, assetId: string) {
    if (!selectedId || !selectedRemoteAddon || savingFlavor || updateInProgress.current || !canUpdateRelease(release)
      || !compatibleAssets(release, selectedFlavor).some((asset) => asset.id === assetId)) return;
    const installationId = selectedId;
    const projectId = selectedRemoteAddon.id;
    if (inferredMatch && !window.confirm(`Update ${updateTargets.map((addon) => addon.relativePath).join(', ')} from ${providerLabel(selectedProvider)} project ${projectId}?\n\nConfirm that these installed add-ons belong to this project.`)) return;
    const confirmedFolderIds = inferredMatch ? updateTargets.map((addon) => addon.id) : undefined;
    updateInProgress.current = true;
    setUpdating(true);
    setUpdateResult(null);
    try {
      await invoke(selectedProvider === 'github' ? 'update_github_addon' : 'update_curseforge_addon', { installationId, addonId: projectId, releaseId: release.id, assetId, ...(confirmedFolderIds ? { confirmedFolderIds } : {}) });
      await refreshAfterMutation(installationId);
      setUpdateResult({ installationId, provider: selectedProvider, projectId, message: `Updated to ${release.tagName ?? release.displayName}. Backup retained.`, failed: false });
    } catch (cause) {
      await refreshInventory(installationId);
      setUpdateResult({ installationId, provider: selectedProvider, projectId, message: String(cause), failed: true });
    } finally {
      updateInProgress.current = false;
      setUpdating(false);
    }
  }

  async function installLocalZip() {
    if (!selectedId) return;
    try {
      setError(null);
      const selected = await open({
        multiple: false,
        title: 'Select add-on ZIP',
        filters: [{ name: 'ZIP archives', extensions: ['zip'] }],
      });
      if (typeof selected !== 'string') return;
      await invoke('install_local_zip', { installationId: selectedId, archivePath: selected });
      await refreshAfterMutation(selectedId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function setPackageEnabled(managedPackage: ManagedPackage, enabled: boolean) {
    try {
      setError(null);
      await invoke('set_local_package_enabled', { packageId: managedPackage.id, enabled });
      await refreshAfterMutation(managedPackage.installationId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function removePackage(managedPackage: ManagedPackage) {
    if (!window.confirm(`Remove "${managedPackage.name}" and keep a rollback backup?`)) return;
    await removeManagedPackage(managedPackage);
  }

  async function removeManagedPackage(managedPackage: ManagedPackage) {
    try {
      setError(null);
      await invoke('remove_local_package', { packageId: managedPackage.id });
      await refreshAfterMutation(managedPackage.installationId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function rollbackOperation(operation: AddonOperation) {
    if (!window.confirm('Restore the backup for this operation?')) return;
    try {
      setError(null);
      await invoke('rollback_addon_operation', { operationId: operation.id });
      await refreshAfterMutation(operation.installationId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function chooseFolder() {
    try {
      setError(null);
      const selected = await open({ directory: true, multiple: false, title: 'Select WoW AddOns directory' });
      if (typeof selected !== 'string') return;
      setInstallationName('');
      setInstallationFlavor(detectFlavor(selected));
      setNameError(null);
      setNameForm({ mode: 'add', addonsPath: selected });
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function changeInstallationFlavor(flavor: GameFlavor) {
    if (!selectedId || flavor === selectedFlavor || savingFlavor || updating) return;
    const installationId = selectedId;
    setSavingFlavor(true);
    setError(null);
    try {
      await invoke('set_installation_flavor', { installationId, flavor });
      setInstallations((items) => items.map((item) => item.id === installationId ? { ...item, flavor } : item));
      if (selectedInstallation.current === installationId) {
        setAddons((items) => items.map((addon) => addon.providerRef ? {
          ...addon, providerRef: { ...addon.providerRef, latestVersion: null, latestReleaseVersion: null, lastCheckedAt: null, lastError: null },
        } : addon));
      }
      await refreshAfterMutation(installationId);
    } catch (cause) {
      if (selectedInstallation.current === installationId) setError(String(cause));
    } finally {
      setSavingFlavor(false);
    }
  }

  function startRename() {
    const installation = installations.find((item) => item.id === selectedId);
    if (!installation) return;
    setError(null);
    setInstallationName(installation.name);
    setNameError(null);
    setNameForm({ mode: 'rename', installationId: installation.id });
  }

  function closeNameForm(mode: InstallationNameForm['mode']) {
    focusAfterClose.current = mode;
    setNameForm(null);
    setNameError(null);
  }

  async function saveInstallationName(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!nameForm || savingName) return;
    if (nameForm.mode === 'add' && scanInProgress.current) {
      setNameError({ message: 'Wait for the current scan to finish before adding an installation.', invalidName: false });
      return;
    }
    const name = installationName.trim();
    if (!name) {
      setNameError({ message: 'Enter an installation name.', invalidName: true });
      nameInputRef.current?.focus();
      return;
    }

    setNameError(null);
    setSavingName(true);
    let installationAdded = false;
    try {
      if (nameForm.mode === 'rename') {
        await invoke('rename_installation', { installationId: nameForm.installationId, name });
        setInstallations((items) => items.map((item) =>
          item.id === nameForm.installationId ? { ...item, name } : item,
        ));
        closeNameForm('rename');
      } else {
        const installation = await invoke<Installation>('add_installation', {
          name,
          addonsPath: nameForm.addonsPath,
          flavor: installationFlavor,
        });
        installationAdded = true;
        const alreadyAdded = installations.some((item) => item.id === installation.id);
        setInstallations((items) =>
          items.some((item) => item.id === installation.id) ? items : [...items, installation],
        );
        setSelectedId(installation.id);
        closeNameForm('add');
        if (alreadyAdded) {
          setError(`This folder is already added as "${installation.name}". Use Rename to change its name.`);
        }
        await scanInstallation(installation.id);
      }
    } catch (cause) {
      if (installationAdded) {
        setError(String(cause));
      } else {
        setNameError({ message: String(cause), invalidName: false });
      }
    } finally {
      setSavingName(false);
    }
  }

  async function adoptAddon(folderId: string) {
    try {
      setError(null);
      await invoke('adopt_addon', { folderId });
      if (selectedId) await refreshInventory(selectedId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function deleteAddon(addon: AddonFolder) {
    if (!selectedId) return;
    if (!window.confirm(`Delete "${addon.relativePath}" from this installation?`)) return;

    const managedPackage = packages.find((item) => item.folders.includes(addon.relativePath));
    if (managedPackage) {
      await removeManagedPackage(managedPackage);
      return;
    }

    try {
      setError(null);
      await invoke('delete_addon_folder', { folderId: addon.id });
      await refreshAfterMutation(selectedId);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function exportDiagnostics() {
    const destination = await save({
      title: 'Export diagnostic bundle',
      defaultPath: 'wow-addon-manager-diagnostics.json',
      filters: [{ name: 'JSON', extensions: ['json'] }],
    });
    if (typeof destination !== 'string') return;
    try {
      setError(null);
      await invoke('export_diagnostics', { destinationPath: destination });
    } catch (cause) {
      setError(String(cause));
    }
  }

  useEffect(() => {
    let active = true;
    invoke<Installation[]>('list_installations').then((items) => {
      if (!active) return;
      setInstallations(items);
      if (items.length === 0) return;
      selectedInstallation.current = items[0].id;
      setSelectedId(items[0].id);
      // The inventory remains usable while the startup checks run through the existing scan queue.
      for (const installation of items) void scanInstallation(installation.id);
    }).catch((cause) => {
      if (active) setError(String(cause));
    });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    if (page !== 'discover' && page !== 'providers') return;
    let active = true;
    const requestId = ++keyCheckRequest.current;
    setKeyCheckError(null);
    invoke<boolean>('has_curseforge_api_key')
      .then((configured) => {
        if (active && requestId === keyCheckRequest.current) setHasCurseForgeKey(configured);
      })
      .catch((cause) => {
        if (active && requestId === keyCheckRequest.current) {
          setHasCurseForgeKey(null);
          setKeyCheckError(String(cause));
        }
      });
    return () => { active = false; };
  }, [page]);

  useEffect(() => {
    if (page !== 'providers') return;
    let active = true;
    setProviderState('loading');
    setProviderError(null);
    invoke<AddonProvider[]>('list_providers')
      .then((items) => {
        if (!Array.isArray(items) || items.length === 0) throw new Error('Invalid provider list.');
        if (active) {
          setProviders(items);
          setProviderState('loaded');
        }
      })
      .catch((cause) => {
        if (active) {
          setProviderError(String(cause));
          setProviderState('error');
        }
      });
    return () => { active = false; };
  }, [page]);

  useEffect(() => {
    selectedInstallation.current = selectedId;
    inventoryRequest.current += 1;
    setMatchAnnouncement('');
    setAddons([]);
    setPackages([]);
    setOperations([]);
    if (selectedId) void refreshInventory(selectedId);
  }, [selectedId]);

  return (
    <main className="app-shell">
      <aside className="sidebar">
        <div className="brand">WAM</div>
        <nav aria-label="Primary navigation">
          <button className={`nav-item${page === 'addons' ? ' active' : ''}`} aria-current={page === 'addons' ? 'page' : undefined} onClick={() => setPage('addons')}>My Add-ons</button>
          <button className={`nav-item${page === 'discover' ? ' active' : ''}`} aria-current={page === 'discover' ? 'page' : undefined} onClick={() => setPage('discover')}>Discover</button>
          <button className={`nav-item${page === 'providers' ? ' active' : ''}`} aria-current={page === 'providers' ? 'page' : undefined} onClick={() => setPage('providers')}>Providers</button>
          <button className="nav-item" disabled>Profiles</button>
          <button className={`nav-item${page === 'activity' ? ' active' : ''}`} aria-current={page === 'activity' ? 'page' : undefined} onClick={() => setPage('activity')}>Activity</button>
        </nav>
        <button ref={addButtonRef} className="secondary-button" onClick={chooseFolder} disabled={!!nameForm || scanning} title={scanning ? 'Wait for the current scan to finish before adding an installation.' : undefined}>Add installation</button>
      </aside>
      <section className="content">
        <header className="topbar">
          <label>
            Installation
            <select value={selectedId ?? ''} onChange={(event) => setSelectedId(event.target.value)} disabled={!!nameForm}>
              {installations.map((item) => (
                <option key={item.id} value={item.id}>{item.name}</option>
              ))}
            </select>
          </label>
          <label>
            Game flavour
            <select value={selectedFlavor} onChange={(event) => void changeInstallationFlavor(event.target.value as GameFlavor)} disabled={!selectedId || !!nameForm || savingFlavor || updating}>
              {gameFlavors.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
            </select>
          </label>
          <div className="topbar-actions">
            <button ref={renameButtonRef} className="secondary-button" onClick={startRename} disabled={!selectedId || !!nameForm}>Rename</button>
            <button className="secondary-button" onClick={exportDiagnostics}>Export diagnostics</button>
            <button className="secondary-button" onClick={installLocalZip} disabled={!selectedId}>Install ZIP</button>
            <button ref={rescanButtonRef} className="primary-button" onClick={rescan} disabled={!selectedId || scanning || !!nameForm}>{scanning ? 'Scanning…' : 'Rescan'}</button>
          </div>
        </header>
        {error && <div className="error-banner" role="alert">{error}</div>}
        {nameForm && (
          <form className="installation-name-form" onSubmit={saveInstallationName} noValidate>
            <div className="installation-name-field">
              <label htmlFor="installation-name">{nameForm.mode === 'add' ? 'Name new installation' : 'Rename installation'}</label>
              <input
                ref={nameInputRef}
                id="installation-name"
                value={installationName}
                onChange={(event) => { setInstallationName(event.target.value); setNameError(null); }}
                aria-invalid={nameError?.invalidName || undefined}
                aria-describedby={nameError ? 'installation-name-error' : undefined}
                required
                disabled={savingName}
              />
              {nameError && <span id="installation-name-error" className="name-error" role="alert">{nameError.message}</span>}
            </div>
            {nameForm.mode === 'add' && (
              <div className="installation-name-field">
                <label htmlFor="installation-flavor">Game flavour</label>
                <select id="installation-flavor" value={installationFlavor} onChange={(event) => setInstallationFlavor(event.target.value as GameFlavor)} disabled={savingName}>
                  {gameFlavors.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                </select>
              </div>
            )}
            <div className="installation-name-actions">
              <button type="submit" className="primary-button" disabled={savingName}>Save</button>
              <button type="button" className="secondary-button" onClick={() => closeNameForm(nameForm.mode)} disabled={savingName}>Cancel</button>
            </div>
          </form>
        )}
        {page === 'discover' ? (
          <section className="discover-panel" aria-labelledby="discover-title">
            <header className="discover-heading">
              <div>
                <h1 id="discover-title">Discover add-ons</h1>
                <p>Search providers in priority order and view releases. GitHub prioritizes WoW topics and Lua, then checks top results for .toc files and ZIP releases. Release metadata is matched to the selected installation’s game flavour. GitHub and CurseForge updates are available for matched installed add-ons. New add-ons require a local ZIP.</p>
              </div>
              <span className="provider-badge">GitHub · CurseForge</span>
            </header>

            <section className="key-setup" aria-labelledby="curseforge-key-title">
              <div className="key-setup-copy">
                <h2 id="curseforge-key-title">CurseForge API key</h2>
                <p>
                  {hasCurseForgeKey === true
                    ? 'A key is configured securely by the app.'
                    : 'Add your CurseForge API key to enable provider searches. The key is sent to the app for secure storage and is not saved in this interface.'}
                </p>
                {hasCurseForgeKey === null && !keyCheckError && <span role="status">Checking key setup…</span>}
              </div>
              <form className="key-setup-form" onSubmit={saveCurseForgeKey}>
                <label htmlFor="curseforge-api-key">CurseForge API key</label>
                <input
                  id="curseforge-api-key"
                  type="password"
                  autoComplete="new-password"
                  value={curseForgeKey}
                  onChange={(event) => setCurseForgeKey(event.target.value)}
                  disabled={savingKey}
                  aria-describedby={keyCheckError ? 'curseforge-key-error' : undefined}
                />
                {keyCheckError && <span id="curseforge-key-error" className="discover-error" role="alert">{keyCheckError}</span>}
                <button className="primary-button" type="submit" disabled={savingKey || !curseForgeKey.trim()}>
                  {savingKey ? 'Saving key…' : 'Save key'}
                </button>
              </form>
            </section>

            <form className="remote-search-form" onSubmit={searchRemoteAddons}>
              <label htmlFor="remote-addon-search">Search add-ons</label>
              <div className="remote-search-controls">
                <input
                  id="remote-addon-search"
                  type="search"
                  value={remoteQuery}
                  onChange={(event) => setRemoteQuery(event.target.value)}
                  placeholder="Search add-on names"
                />
                <button className="primary-button" type="submit" disabled={!remoteQuery.trim()}>
                  {searchState === 'loading' ? 'Search again' : 'Search'}
                </button>
              </div>
              {searchError && <p className="discover-error" role="alert">Search failed: {searchError}</p>}
              {searchState === 'loading' && <p className="discover-status" role="status">Searching providers…</p>}
              {searchState === 'loaded' && !searchError && remoteResults.length === 0 && (
                <p className="discover-empty" role="status">No add-ons found. Try a different search.</p>
              )}
            </form>

            {remoteResults.length > 0 && (
              <div className="discover-results" aria-label="Search results">
                {remoteResults.map((addon) => (
                  <article className={`remote-addon-card${selectedRemoteAddon?.id === addon.id && selectedRemoteAddon.provider === addon.provider ? ' selected' : ''}`} key={`${addon.provider}:${addon.id}`}>
                    <div className="remote-addon-details">
                      <div className="remote-addon-title">
                        <h2>{addon.name}</h2>
                        <span className="provider-badge">{providerLabel(addon.provider)}</span>
                        {addon.provider.toLowerCase() === 'github' && addon.websiteUrl?.startsWith('https://github.com/') && (
                          <a className="repo-link" href={addon.websiteUrl} target="_blank" rel="noopener noreferrer">
                            {addon.id}<span aria-hidden="true"> ↗</span>
                          </a>
                        )}
                      </div>
                      <p>{addon.summary || 'No description provided.'}</p>
                    </div>
                    <button className="secondary-button" type="button" onClick={() => selectRemoteAddon(addon)}>
                      {selectedRemoteAddon?.id === addon.id && selectedRemoteAddon.provider === addon.provider ? 'Selected' : 'View releases'}
                    </button>
                  </article>
                ))}
              </div>
            )}

            {selectedRemoteAddon && (
              <section className="release-panel" aria-labelledby="release-title">
                <h2 id="release-title">Releases for {selectedRemoteAddon.name}</h2>
                <p className="compatibility-note">Releases for {flavorLabel(selectedFlavor)}. Compatibility is based on reported game versions or ZIP names; unknown releases require manual review.</p>
                {updateTargets.length > 0 && (
                  <p className="installed-version">
                    Installed version{new Set(installedVersions).size > 1 ? 's' : ''}: {Array.from(new Set(installedVersions)).join(', ') || 'Unknown'}
                    {updateTargets.some((addon) => !updateTarget(addon, selectedProvider)?.version) && ' · At least one local version cannot be compared.'}
                  </p>
                )}
                {inferredMatch && (
                  <p className="compatibility-note">Possible local match: {updateTargets.map((addon) => addon.relativePath).join(', ')}. Confirm the {providerLabel(selectedProvider)} project when updating.</p>
                )}
                {visibleUpdateResult && (
                  <p role={visibleUpdateResult.failed ? 'alert' : 'status'} className={visibleUpdateResult.failed ? 'discover-error' : 'discover-status'}>
                    {visibleUpdateResult.message}
                  </p>
                )}
                {updating && <p role="status">Downloading and updating add-on…</p>}
                {releaseState === 'loading' && <p role="status">Loading releases…</p>}
                {releaseError && <p className="discover-error" role="alert">Could not load releases: {releaseError}</p>}
                {releaseState === 'loaded' && !releaseError && remoteReleases.length === 0 && (
                  <p className="discover-empty" role="status">No releases are available for this add-on.</p>
                )}
                {remoteReleases.length > 0 && (
                  <ul className="release-options">
                    {[...remoteReleases].sort((left, right) => {
                      const rank = (release: RemoteRelease) => ({ compatible: 0, unknown: 1, incompatible: 2 })[releaseCompatibility(release, selectedFlavor)];
                      return rank(left) - rank(right);
                    }).map((release) => (
                      <li className="release-option" key={release.id}>
                        <span className="release-option-content">
                          <strong>{release.displayName}</strong>
                          {release.tagName && release.tagName !== release.displayName && <span>Tag: {release.tagName}</span>}
                          <span>{release.releaseType} · {release.fileName}</span>
                          <span>Reported game versions: {release.gameVersions.length ? release.gameVersions.join(', ') : 'Not specified'}</span>
                          {releaseCompatibility(release, selectedFlavor) === 'compatible' && <span className="update-available">Compatible with {flavorLabel(selectedFlavor)}</span>}
                          {releaseCompatibility(release, selectedFlavor) === 'incompatible' && <span className="unavailable-label">Incompatible with {flavorLabel(selectedFlavor)}</span>}
                          {releaseCompatibility(release, selectedFlavor) === 'unknown' && <span className="release-version-status">Game flavour compatibility unknown</span>}
                          {!release.available && <span className="unavailable-label">Download availability not confirmed</span>}
                        </span>
                        {releaseComparison(release) === 'installed' && <span className="release-version-status">Installed version</span>}
                        {releaseComparison(release) === 'older' && <span className="release-version-status">Older than installed</span>}
                        {releaseComparison(release) === 'newer' && (
                          <div className="release-update-actions">
                            <span className="update-available">Update available</span>
                            {!canUpdateRelease(release) && <span className="release-version-status">No compatible downloadable update ZIP available</span>}
                            {canUpdateRelease(release) && compatibleAssets(release, selectedFlavor).map((asset) => (
                              <button key={asset.id} className="primary-button" type="button" disabled={updating || savingFlavor}
                                onClick={() => updateRemoteAddon(release, asset.id)}>
                                {compatibleAssets(release, selectedFlavor).length === 1 ? `Update to ${release.tagName ?? release.displayName}` : `Update using ${asset.name}`}
                              </button>
                            ))}
                          </div>
                        )}
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            )}
          </section>
        ) : page === 'providers' ? (
          <section className="providers-panel" aria-labelledby="providers-title">
            <h1 id="providers-title">Providers</h1>
            <p id="provider-order-help">
              Move providers up or down to set matching priority. Each unmatched add-on uses the first provider
              that verifies its declared project reference.
            </p>
            <p>
              Disabled providers are skipped during scans. Existing matches stay saved, but release checks pause.
              Clear an add-on’s match to use the new order on its next scan.
            </p>
            {providerState === 'loading' && <p role="status">Loading providers…</p>}
            {providerError && <p className="discover-error" role="alert">{providerError}</p>}
            <p className="provider-announcement" role="status" aria-live="polite">{providerAnnouncement}</p>
            {providerState === 'loaded' && (
              <ol ref={providerListRef} className="provider-list" aria-label="Provider priority" aria-describedby="provider-order-help" aria-busy={savingProviders}>
                {providers.map((provider, index) => (
                  <li className="provider-row" data-provider={provider.id} key={provider.id}>
                    <div className="provider-details">
                      <strong>{index + 1}. {provider.name}</strong>
                      <label>
                        <input
                          type="checkbox"
                          aria-label={`Enable ${provider.name} for scans`}
                          checked={provider.scanEnabled}
                          disabled={savingProviders}
                          onChange={(event) => setProviderScanEnabled(provider.id, event.target.checked)}
                        />
                        Enabled for scans
                      </label>
                      <p>
                        {provider.id === 'github'
                          ? 'Public GitHub repositories. Matches X-GitHub or X-Repository metadata. No API key required.'
                          : 'Matches X-Curse-Project-ID metadata. Requires a CurseForge API key.'}
                      </p>
                    </div>
                    <div className="provider-order-actions">
                      <button
                        type="button"
                        className="secondary-button"
                        aria-label={`Move ${provider.name} up`}
                        disabled={savingProviders || index === 0}
                        onClick={() => moveProvider(index, -1)}
                      >Move up</button>
                      <button
                        type="button"
                        className="secondary-button"
                        aria-label={`Move ${provider.name} down`}
                        disabled={savingProviders || index === providers.length - 1}
                        onClick={() => moveProvider(index, 1)}
                      >Move down</button>
                    </div>
                  </li>
                ))}
              </ol>
            )}
            <p>Provider errors are reported, not treated as missing add-ons. Reordering does not change installed files.</p>
            <button type="button" className="secondary-button" onClick={() => setPage('discover')}>Configure CurseForge API key</button>
          </section>
        ) : page === 'activity' ? (
          <section className="activity-panel" aria-label="Activity history">
            <h1>Activity</h1>
            {operations.map((operation) => (
              <article className="operation-row" key={operation.id}>
                <div>
                  <strong>{operation.operationType}</strong>
                  <span className={`operation-status status-${operation.status.toLowerCase()}`}>{operation.status}</span>
                  <p>{operation.summary}</p>
                  <time>{operation.startedAt}</time>
                </div>
                {operation.backupPath && operation.status !== 'Failed' && (
                  <button className="secondary-button" onClick={() => rollbackOperation(operation)}>Rollback</button>
                )}
              </article>
            ))}
            {operations.length === 0 && <div className="empty-state">No local operations recorded.</div>}
          </section>
        ) : (
        <>
        {matchAnnouncement && <p className="match-announcement" role="status">{matchAnnouncement}</p>}
        {packages.length > 0 && (
          <section className="managed-packages" aria-label="Managed add-ons">
            {packages.map((addon) => (
              <article className="managed-package" key={addon.id}>
                <div>
                  <strong>{addon.name}</strong>
                  <span>{addon.enabled ? 'Enabled' : 'Disabled'}</span>
                  <small>{addon.folders.join(', ')}</small>
                </div>
                <button className="secondary-button" onClick={() => setPackageEnabled(addon, !addon.enabled)}>
                  {addon.enabled ? 'Disable' : 'Enable'}
                </button>
                <button className="secondary-button" onClick={() => removePackage(addon)}>Remove</button>
              </article>
            ))}
          </section>
        )}
        <div className="layout-toolbar">
          <input
            className="addon-search"
            type="search"
            aria-label="Search installed add-ons"
            placeholder="Search add-ons"
            value={addonSearch}
            onChange={(event) => setAddonSearch(event.target.value)}
          />
          <div className="layout-toggle" role="group" aria-label="Add-on layout">
            <button type="button" aria-pressed={layout === 'grid'} onClick={() => setLayout('grid')}>Grid</button>
            <button type="button" aria-pressed={layout === 'list'} onClick={() => setLayout('list')}>List</button>
          </div>
        </div>
        <div className={`addon-grid${layout === 'list' ? ' addon-list' : ''}`} role="region" aria-label="Add-ons" tabIndex={0}>
          {filteredAddons.map((addon) => (
            <article className="addon-card" key={addon.id}>
              <div className="addon-info">
                <div className="addon-heading">
                  <div className="addon-title">
                    <h2>{addon.modules[0]?.title ?? addon.relativePath}</h2>
                    {addon.providerRef && (
                      <span className="provider-badge" data-provider={addon.providerRef.provider}>
                        {providerLabel(addon.providerRef.provider)}
                      </span>
                    )}
                  </div>
                  <span className={`status status-${addon.status.toLowerCase()}`}>{addon.status}</span>
                </div>
                {availableUpdates.has(addon.id) && <span className="update-available addon-update-state">Update available</span>}
                {addon.newSincePreviousScan && <span className="new-state">New</span>}
                <p className="folder-name">{addon.relativePath}</p>
                {addon.providerRef && (
                  <div className="addon-provider">
                    <span>{addon.providerRef.projectId}</span>
                    <span>Latest release: {addon.providerRef.latestVersion ?? 'Not available'}</span>
                    {addon.providerRef.lastCheckedAt && <span>Last successful check: <time dateTime={addon.providerRef.lastCheckedAt}>{addon.providerRef.lastCheckedAt}</time></span>}
                    <small>Latest release for the assigned game flavour, where reported.</small>
                    {addon.providerRef.lastError && <span className="discover-error" role="note">Release check failed: {addon.providerRef.lastError}</span>}
                  </div>
                )}
              </div>
              <div className="addon-actions">
                {availableUpdates.has(addon.id) && addon.providerRef && (
                  <button className="primary-button" type="button" onClick={() => viewInstalledUpdate(addon)}>View update</button>
                )}
                {addon.status === 'unmanaged' && (
                  <button className="secondary-button adopt-button" onClick={() => adoptAddon(addon.id)}>
                    Adopt add-on
                  </button>
                )}
                {addon.status !== 'missing' && (
                  <button className="secondary-button delete-button" onClick={() => deleteAddon(addon)}>
                    Delete
                  </button>
                )}
                {addon.providerRef && (
                  <button
                    className="secondary-button"
                    onClick={() => clearProvider(addon.id)}
                    disabled={clearingProvider !== null || scanning}
                  >{clearingProvider === addon.id ? 'Clearing match…' : 'Clear provider match'}</button>
                )}
              </div>
              <div className="addon-modules">
                {addon.modules.map((module) => (
                  <div className="module" key={module.relativePath}>
                    <span>{module.relativePath}</span>
                    {module.version && <span>v{module.version}</span>}
                    {module.warnings.length > 0 && (
                      <span
                        className="warning"
                        title={module.warnings.join('\n')}
                        aria-label={`Warnings: ${module.warnings.join('; ')}`}
                        role="note"
                      >
                        Warnings: {module.warnings.length}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            </article>
          ))}
          {selectedId && addons.length === 0 && (
            <div className="empty-state">No add-ons found in the selected AddOns directory.</div>
          )}
          {addons.length > 0 && filteredAddons.length === 0 && (
            <div className="empty-state">No add-ons match your search.</div>
          )}
        </div>
        </>
        )}
      </section>
    </main>
  );
}
