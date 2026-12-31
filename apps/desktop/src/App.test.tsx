// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';

const invoke = vi.hoisted(() => vi.fn());
const open = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open, save: vi.fn() }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('add-on layout', () => {
  let container: HTMLDivElement;
  let root: Root;

  function button(label: string): HTMLButtonElement {
    const result = Array.from(container.querySelectorAll('button'))
      .find((element) => element.textContent === label);
    if (!result) throw new Error(`Button not found: ${label}`);
    return result;
  }

  beforeEach(async () => {
    invoke.mockReset();
    open.mockReset();
    vi.stubGlobal('confirm', vi.fn());
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') {
        return Promise.resolve([{ id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null }]);
      }
      if (command === 'list_addons') {
        return Promise.resolve([{
          id: 'addon', relativePath: 'Example', status: 'unmanaged', newSincePreviousScan: true,
          modules: [{ relativePath: 'Example.toc', title: 'Example add-on', version: '1.0', warnings: [] }],
        }]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
  });

  it('switches layouts without losing add-on details or actions', async () => {
    const region = container.querySelector<HTMLElement>('[role="region"][aria-label="Add-ons"]');
    expect(region?.tabIndex).toBe(0);
    expect(button('Grid').getAttribute('aria-pressed')).toBe('true');
    expect(button('List').getAttribute('aria-pressed')).toBe('false');
    expect(container.querySelector('.addon-list')).toBeNull();

    button('List').focus();
    expect(document.activeElement).toBe(button('List'));
    await act(async () => { button('List').click(); });
    expect(button('List').getAttribute('aria-pressed')).toBe('true');
    expect(button('Grid').getAttribute('aria-pressed')).toBe('false');
    expect(container.querySelector('.addon-list')?.textContent).toContain('Example add-on');
    expect(container.querySelector('.addon-list')?.textContent).toContain('v1.0');

    await act(async () => { button('Adopt add-on').click(); });
    expect(invoke).toHaveBeenCalledWith('adopt_addon', { folderId: 'addon' });

    await act(async () => { button('Grid').click(); });
    expect(button('Grid').getAttribute('aria-pressed')).toBe('true');
    expect(container.querySelector('.addon-list')).toBeNull();
    expect(container.textContent).toContain('Example add-on');
  });

  it('requires confirmation before deleting an add-on', async () => {
    const confirmMock = vi.mocked(window.confirm);
    confirmMock.mockReturnValue(false);

    await act(async () => { button('Delete').click(); });
    expect(confirmMock).toHaveBeenCalledWith('Delete "Example" from this installation?');
    expect(invoke).not.toHaveBeenCalledWith('delete_addon_folder', expect.anything());

    confirmMock.mockReturnValue(true);
    await act(async () => { button('Delete').click(); });
    expect(invoke).toHaveBeenCalledWith('delete_addon_folder', { folderId: 'addon' });
  });

  it('keeps the empty state visible when switching layouts', async () => {
    invoke.mockResolvedValue([]);
    await act(async () => { button('Rescan').click(); });
    await act(async () => { button('List').click(); });

    expect(button('List').getAttribute('aria-pressed')).toBe('true');
    expect(container.textContent).toContain('No add-ons found in the selected AddOns directory.');
  });

  it('shows descriptive warning text when hovering the warning count', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'list_addons') {
        return Promise.resolve([{
          id: 'addon', relativePath: 'Example', status: 'unmanaged', newSincePreviousScan: false,
          modules: [{
            relativePath: 'Example.toc',
            title: 'Example add-on',
            warnings: [
              'Line 1 is not a metadata header',
              'Line 4 has a malformed metadata header',
            ],
          }],
        }]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Rescan').click(); });

    const warning = container.querySelector<HTMLElement>('.warning');
    expect(warning?.textContent).toBe('Warnings: 2');
    expect(warning?.getAttribute('title')).toBe(
      'Line 1 is not a metadata header\nLine 4 has a malformed metadata header',
    );
  });

  it('searches installed add-ons by name or folder and shows when no results match', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'list_addons') {
        return Promise.resolve([
          {
            id: 'addon-one', relativePath: 'QuestHelper', status: 'adopted', newSincePreviousScan: false,
            modules: [{ relativePath: 'QuestHelper/QuestHelper.toc', title: 'Quest Helper', author: 'A. Dev', warnings: [] }],
          },
          {
            id: 'addon-two', relativePath: 'AuctionTools', status: 'unmanaged', newSincePreviousScan: false,
            modules: [{ relativePath: 'AuctionTools/AuctionTools.toc', title: 'Auction Tools', author: 'B. Dev', warnings: [] }],
          },
        ]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Rescan').click(); });

    const search = container.querySelector<HTMLInputElement>('[aria-label="Search installed add-ons"]');
    expect(search).not.toBeNull();
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'qUeSt');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(1);
    expect(container.querySelector('.addon-card')?.textContent).toContain('Quest Helper');
    expect(container.querySelector('.addon-card')?.textContent).not.toContain('Auction Tools');

    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'AuctionTools');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(1);
    expect(container.querySelector('.addon-card')?.textContent).toContain('Auction Tools');

    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'missing-addon');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(0);
    expect(container.textContent).toContain('No add-ons match your search.');
  });

  it('creates a named installation only after the user saves', async () => {
    open.mockResolvedValue('/new/AddOns');
    invoke.mockImplementation((command: string) => {
      if (command === 'add_installation') {
        return Promise.resolve({ id: 'new', name: 'Classic', addonsPath: '/new/AddOns', lastScannedAt: null });
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });

    await act(async () => { button('Add installation').click(); });
    expect(invoke).not.toHaveBeenCalledWith('add_installation', expect.anything());
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    expect(input).not.toBeNull();
    expect(document.activeElement).toBe(input);
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  Classic  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });

    expect(invoke).toHaveBeenCalledWith('add_installation', { name: 'Classic', addonsPath: '/new/AddOns' });
    expect(container.querySelector('select')?.value).toBe('new');
    expect(container.querySelector('select')?.textContent).toContain('Classic');
    expect(document.activeElement).toBe(button('Add installation'));
  });

  it('cancels a new installation without creating it', async () => {
    open.mockResolvedValue('/new/AddOns');
    await act(async () => { button('Add installation').click(); });
    await act(async () => { button('Cancel').click(); });

    expect(invoke).not.toHaveBeenCalledWith('add_installation', expect.anything());
    expect(container.querySelector('#installation-name')).toBeNull();
    expect(document.activeElement).toBe(button('Add installation'));
  });

  it('reports an already-added directory without silently renaming it', async () => {
    open.mockResolvedValue('/AddOns');
    invoke.mockImplementation((command: string) => {
      if (command === 'add_installation') {
        return Promise.resolve({ id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null });
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Add installation').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, 'Different');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });

    expect(container.textContent).toContain('This folder is already added as "WoW".');
    expect(invoke).not.toHaveBeenCalledWith('rename_installation', expect.anything());
    expect(container.querySelector('select')?.textContent).toContain('WoW');
  });

  it('renames the selected installation and keeps it selected', async () => {
    await act(async () => { button('Rename').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    expect(input?.value).toBe('WoW');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  Retail  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });

    expect(invoke).toHaveBeenCalledWith('rename_installation', { installationId: 'game', name: 'Retail' });
    expect(container.querySelector('select')?.value).toBe('game');
    expect(container.querySelector('select')?.textContent).toContain('Retail');
    expect(document.activeElement).toBe(button('Rename'));
  });

  it('rejects blank names and cancels without changing the installation', async () => {
    await act(async () => { button('Rename').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });
    expect(container.textContent).toContain('Enter an installation name.');
    expect(input?.getAttribute('aria-invalid')).toBe('true');
    expect(invoke).not.toHaveBeenCalledWith('rename_installation', expect.anything());

    await act(async () => { button('Cancel').click(); });
    expect(container.querySelector('#installation-name')).toBeNull();
    expect(container.querySelector('select')?.textContent).toContain('WoW');
    expect(document.activeElement).toBe(button('Rename'));
  });

  it('shows a save error without dismissing the rename form', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'rename_installation') return Promise.reject('Database unavailable');
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve([]);
    });
    await act(async () => { button('Rename').click(); });
    await act(async () => { button('Save').click(); });

    expect(container.textContent).toContain('Database unavailable');
    expect(container.querySelector<HTMLInputElement>('#installation-name')?.value).toBe('WoW');
    expect(container.querySelector('#installation-name')?.getAttribute('aria-invalid')).not.toBe('true');
    expect(document.activeElement).toBe(container.querySelector('#installation-name'));
    expect(container.querySelector('select')?.textContent).toContain('WoW');
  });

  it('installs a local ZIP and refreshes management state', async () => {
    open.mockResolvedValue('/tmp/Example.zip');
    invoke.mockImplementation((command: string) => {
      if (command === 'install_local_zip') {
        return Promise.resolve({
          id: 'package',
          installationId: 'game',
          name: 'Example',
          enabled: true,
          sourceName: 'Example.zip',
          folders: ['Example'],
          backupPath: '/tmp/backup',
        });
      }
      if (command === 'list_managed_packages') {
        return Promise.resolve([{
          id: 'package',
          installationId: 'game',
          name: 'Example',
          enabled: true,
          sourceName: 'Example.zip',
          folders: ['Example'],
          backupPath: '/tmp/backup',
        }]);
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });

    await act(async () => { button('Install ZIP').click(); });

    expect(invoke).toHaveBeenCalledWith('install_local_zip', {
      installationId: 'game',
      archivePath: '/tmp/Example.zip',
    });
    expect(container.textContent).toContain('Example');
  });

  it('lets the user configure a CurseForge key without retaining the value', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    expect(container.textContent).toContain('Add your CurseForge API key');
    const keyInput = container.querySelector<HTMLInputElement>('#curseforge-api-key');
    expect(keyInput?.type).toBe('password');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(keyInput, 'secret-key-value');
      keyInput?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save key').click(); });

    expect(invoke).toHaveBeenCalledWith('set_curseforge_api_key', { apiKey: 'secret-key-value' });
    expect(keyInput?.value).toBe('');
    expect(container.textContent).toContain('A key is configured securely by the app.');
    expect(container.textContent).not.toContain('secret-key-value');
  });

  it('shows CurseForge search results, release metadata, and the empty state', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        return Promise.resolve([{
          provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: 'Raid planning tools',
          websiteUrl: 'https://example.invalid/addon',
        }]);
      }
      if (command === 'list_remote_releases') {
        return Promise.resolve([{
          id: 'release-1', displayName: '1.2.0', fileName: 'RaidHelper.zip',
          releaseType: 'Release', gameVersions: ['11.0.2'], available: true,
        }]);
      }
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    expect(invoke).toHaveBeenCalledWith('search_remote_addons', { query: 'raid' });
    expect(container.textContent).toContain('Raid Helper');
    expect(container.textContent).toContain('CurseForge');
    expect(container.textContent).toContain('Raid planning tools');

    await act(async () => { button('View releases').click(); });
    expect(invoke).toHaveBeenCalledWith('list_remote_releases', { provider: 'CurseForge', addonId: '42' });
    expect(container.textContent).toContain('Reported game versions: 11.0.2');
    expect(container.textContent).toContain('compatibility with the selected game flavour is not verified');
    expect(container.textContent).toContain('RaidHelper.zip');

    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') return Promise.resolve([]);
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });
    await act(async () => { button('Search').click(); });
    expect(container.textContent).toContain('No add-ons found. Try a different search.');
  });

  it('reports remote search failures accessibly', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      if (command === 'search_remote_addons') return Promise.reject('CurseForge key unavailable');
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'something');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Search failed: CurseForge key unavailable');
  });

  it('shows release availability without offering remote installation', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        return Promise.resolve([{ provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: '', websiteUrl: null }]);
      }
      if (command === 'list_remote_releases') {
        return Promise.resolve([
          { id: 'old', displayName: 'Old build', fileName: 'old.zip', releaseType: 'Release', gameVersions: [], available: false },
          { id: 'current', displayName: 'Current build', fileName: 'current.zip', releaseType: 'Release', gameVersions: ['11.0.2'], available: true },
        ]);
      }
      return Promise.resolve([]);
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });

    expect(container.textContent).toContain('Download availability not confirmed');
    expect(container.textContent).toContain('Remote installation is not available yet.');
    expect(Array.from(container.querySelectorAll('button')).some((element) => element.textContent === 'Install selected release')).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith('install_remote_release', expect.anything());
  });

  it('ignores stale remote search responses', async () => {
    let resolveFirst: ((value: unknown) => void) | undefined;
    let searchCalls = 0;
    invoke.mockImplementation((command: string, args?: { query?: string }) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        searchCalls += 1;
        if (searchCalls === 1) return new Promise((resolve) => { resolveFirst = resolve; });
        return Promise.resolve([{ provider: 'CurseForge', id: 'new', name: `Result ${args?.query}`, summary: '', websiteUrl: null }]);
      }
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    const submitQuery = async (value: string) => {
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, value);
        search?.dispatchEvent(new Event('input', { bubbles: true }));
      });
      await act(async () => { button(searchCalls === 0 ? 'Search' : 'Search again').click(); });
    };
    await submitQuery('first');
    await submitQuery('second');
    await act(async () => { resolveFirst?.([{ provider: 'CurseForge', id: 'old', name: 'Stale Result', summary: '', websiteUrl: null }]); });

    expect(container.textContent).toContain('Result second');
    expect(container.textContent).not.toContain('Stale Result');
  });

  it('does not replace a newly saved key status with an earlier status check', async () => {
    let resolveStatus: ((value: boolean) => void) | undefined;
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return new Promise((resolve) => { resolveStatus = resolve; });
      return Promise.resolve([]);
    });
    await act(async () => { button('Discover').click(); });
    const keyInput = container.querySelector<HTMLInputElement>('#curseforge-api-key');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(keyInput, 'secret-key-value');
      keyInput?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save key').click(); });
    await act(async () => { resolveStatus?.(false); });
    expect(container.textContent).toContain('A key is configured securely by the app.');
  });

  it('finishes loading releases when the selected installation changes', async () => {
    let resolveReleases: ((value: unknown) => void) | undefined;
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
        { id: 'other', name: 'Classic', addonsPath: '/Classic/AddOns', lastScannedAt: null },
      ]);
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') return Promise.resolve([
        { provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: '', websiteUrl: null },
      ]);
      if (command === 'list_remote_releases') return new Promise((resolve) => { resolveReleases = resolve; });
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });
    const installation = container.querySelector<HTMLSelectElement>('select');
    await act(async () => {
      if (!installation) throw new Error('Installation selector not found');
      installation.value = 'other';
      installation.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await act(async () => {
      resolveReleases?.([{ id: '1', displayName: '1.0', fileName: 'raid.zip', releaseType: 'Release', gameVersions: [], available: true }]);
    });

    expect(container.textContent).not.toContain('Loading releases');
    expect(container.textContent).toContain('raid.zip');
    expect(container.textContent).toContain('Remote installation is not available yet.');
  });
});
