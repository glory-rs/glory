const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const { chromium } = require(process.env.GLORY_PLAYWRIGHT || '../../tests/playwright/node_modules/playwright');

const [splitSite, monolithicSite] = process.argv.slice(2).map(directory => path.resolve(directory));
assert.ok(splitSite && monolithicSite, 'Pass the split and monolithic release directories');
const chunk = '**/__glory_split/*/split_report.wasm';
const checks = [];

async function serve(site) {
    const server = http.createServer((req, res) => {
        const url = new URL(req.url, 'http://localhost');
        if (url.pathname === '/favicon.ico') {
            res.writeHead(204).end();
            return;
        }
        const asset = url.pathname.startsWith('/assets/');
        const isSsr = url.pathname === '/report' && url.searchParams.has('ssr');
        const name = asset ? url.pathname.slice('/assets/'.length) : isSsr ? 'ssr-report.html' : 'csr.html';
        const file = path.resolve(site, name);
        if (!file.startsWith(site + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
            res.writeHead(404).end();
            return;
        }
        const brotli = req.headers['accept-encoding']?.split(',').some(value => value.trim() === 'br')
            && fs.existsSync(file + '.br');
        const body = fs.readFileSync(brotli ? file + '.br' : file);
        res.setHeader('Content-Type', name.endsWith('.wasm') ? 'application/wasm' : asset ? 'text/javascript' : 'text/html');
        res.setHeader('Content-Length', body.length);
        res.setHeader('Vary', 'Accept-Encoding');
        if (brotli) res.setHeader('Content-Encoding', 'br');
        res.end(body);
    });
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    return { server, url: `http://127.0.0.1:${server.address().port}` };
}

async function startupBytes(page) {
    return page.evaluate(() => {
        const entries = performance.getEntriesByType('resource').filter(entry => /\.(js|wasm)$/.test(entry.name));
        const sizes = { wasm: 0, javascript: 0, encoded: 0, decoded: 0 };
        for (const entry of entries) {
            const type = entry.name.endsWith('.wasm') ? 'wasm' : 'javascript';
            sizes[type] += entry.encodedBodySize;
            sizes.encoded += entry.encodedBodySize;
            sizes.decoded += entry.decodedBodySize;
        }
        return { ...sizes, urls: entries.map(entry => new URL(entry.name).pathname) };
    });
}

async function check(browser, run) {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    try {
        const result = await run(page);
        assert.deepEqual(errors, []);
        return result;
    } finally {
        await page.close();
    }
}

function link(page, name) {
    return page.getByRole('link', { name, exact: true });
}

async function start(page, url) {
    await page.goto(url, { waitUntil: 'domcontentloaded' });
    await page.waitForFunction(() => window.ready || window.startError);
    assert.equal(await page.evaluate(() => window.startError), null);
}

async function report(page, count) {
    await page.waitForFunction(() => location.pathname === '/report' && document.querySelector('.report'));
    assert.match(await page.locator('.report').textContent(), /Monthly report/);
    await page.getByRole('button', { name: 'Acknowledge report' }).click();
    await page.waitForFunction(value => document.querySelector('.report-count')?.textContent === value, String(count));
}

(async () => {
    const split = await serve(splitSite);
    const monolithic = await serve(monolithicSite);
    const executable = process.env.GLORY_CHROME || (process.platform === 'win32' && [
        'C:/Program Files/Google/Chrome/Application/chrome.exe',
        'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    ].find(file => fs.existsSync(file)));
    let browser;
    try {
        browser = await chromium.launch({ headless: true, ...(executable ? { executablePath: executable } : {}) });
        const monolithicStartup = await check(browser, async page => {
            await start(page, monolithic.url);
            return startupBytes(page);
        });
        const splitStartup = await check(browser, async page => {
            let requests = 0;
            await page.route(chunk, async route => {
                requests += 1;
                if (requests === 1) {
                    await route.fulfill({ status: 503, headers: { 'Cache-Control': 'no-store' } });
                } else {
                    await route.continue();
                }
            });
            await start(page, split.url);
            assert.equal(requests, 0);
            const startup = await startupBytes(page);
            assert.ok(startup.urls.some(url => /\/__glory_split\/[a-f0-9]{64}\/.*_bg\.wasm$/.test(url)));
            assert.ok(!startup.urls.some(url => url.endsWith('/split_report.wasm')));
            await page.locator('.shell-editor').fill('client draft');
            await page.evaluate(() => { window.editor = document.querySelector('.shell-editor'); });
            await link(page, 'Report').click();
            await page.waitForFunction(() => demo.link_results().includes('ChunkLoad'));
            assert.equal(new URL(page.url()).pathname, '/');
            assert.equal(await page.locator('.report').count(), 0);
            await link(page, 'Report').click();
            await report(page, 1);
            assert.equal(requests, 2);
            assert.equal(await page.evaluate(() => window.editor === document.querySelector('.shell-editor')), true);
            assert.equal(await page.locator('.shell-editor').inputValue(), 'client draft');
            await link(page, 'Home').click();
            await page.waitForURL(split.url + '/');
            await link(page, 'Report').click();
            await report(page, 2);
            assert.equal(requests, 2);
            return startup;
        });
        for (const startup of [monolithicStartup, splitStartup]) {
            assert.ok(startup.encoded > 0 && startup.encoded < startup.decoded, 'Expected compressed JS and Wasm');
        }
        assert.ok(splitStartup.encoded < monolithicStartup.encoded,
            `Expected smaller initial JS + WASM: ${splitStartup.encoded} vs ${monolithicStartup.encoded}`);
        checks.push('Smaller compressed first load with no report request, 503 retry, cached re-entry, shared reactive state');

        await check(browser, async page => {
            let release;
            const gate = new Promise(resolve => { release = resolve; });
            await page.route(chunk, async route => {
                await gate;
                await route.continue();
            });
            await start(page, split.url);
            const request = page.waitForRequest(chunk);
            await link(page, 'Report').click();
            await request;
            await link(page, 'One').click();
            await page.waitForURL('**/page/1');
            await page.waitForFunction(() => demo.link_results().includes('Err(Superseded)'));
            const response = page.waitForResponse(chunk);
            release();
            assert.equal((await response).ok(), true);
            await page.locator('.route-value').waitFor();
            assert.equal(await page.locator('.report').count(), 0);
            assert.equal(new URL(page.url()).pathname, '/page/1');
            await link(page, 'Report').click();
            await report(page, 1);
        });
        checks.push('A newer navigation supersedes a pending report and can later reuse the loaded chunk');

        await check(browser, async page => {
            let requests = 0;
            await page.route(chunk, async route => {
                requests += 1;
                if (requests === 1) {
                    await page.evaluate(() => {
                        const editor = document.querySelector('.shell-editor');
                        window.serverEditor = editor;
                        editor.value = 'typed before hydration';
                        editor.focus();
                        editor.setSelectionRange(2, 7);
                        window.serverReport = document.querySelector('.report');
                    });
                    await route.fulfill({ status: 503, headers: { 'Cache-Control': 'no-store' } });
                } else {
                    await route.continue();
                }
            });
            await page.goto(split.url + '/report?ssr=1', { waitUntil: 'domcontentloaded' });
            await page.waitForFunction(() => window.startError?.includes('ChunkLoad'));
            assert.equal(await page.evaluate(() => Boolean(window.ready)), false);
            assert.equal(await page.locator('#route-seed').count(), 1);
            assert.equal(await page.evaluate(() => window.serverReport === document.querySelector('.report')), true);
            await page.evaluate(() => window.startDemo());
            await page.waitForFunction(() => window.ready);
            assert.equal(requests, 2);
            assert.equal(await page.evaluate(() => window.serverEditor === document.querySelector('.shell-editor')), true);
            assert.equal(await page.evaluate(() => window.serverReport === document.querySelector('.report')), true);
            assert.equal(await page.locator('.shell-editor').inputValue(), 'typed before hydration');
            assert.deepEqual(await page.locator('.shell-editor').evaluate(editor => [
                editor.selectionStart, editor.selectionEnd, editor === document.activeElement,
            ]), [2, 7, true]);
            await report(page, 1);
        });
        checks.push('SSR report survives a failed load, adopts the same DOM on retry, preserves the dirty editor and runs split event handlers');
        console.log(JSON.stringify({
            browser: browser.version(),
            firstLoad: { monolithic: monolithicStartup, split: splitStartup },
            checks,
        }, null, 2));
    } finally {
        if (browser) await browser.close();
        split.server.close();
        monolithic.server.close();
    }
})().catch(error => { console.error(error); process.exitCode = 1; });
