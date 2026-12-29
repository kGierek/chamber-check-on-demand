#include <math.h>
// A synthetic ViceHook.dll with the parts of build 1.0.2.1 that the mod reads: the player's
// ped, its weapon component and a held weapon object, plus the natives, which check the
// number of cells and the ped handle. Runs scripted cases under Wine; every line printed
// with "case" is followed by what the mod shows on the screen.
//
//   mock.exe <the .asi> [build]
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define API __declspec(dllexport)
#define IMAGE 0xB06D000u
#define BUILD 1794606036u
#define PED0 0x1234567812345678ull
#define PED1 7ull
#define GUN0 0x99887766ull
#define GUN1 3ull
typedef void (*Entry)(void);

static uint8_t *image;
static void *main_fiber, *script_fiber;
static HMODULE script_module;
static Entry script_entry, unload_handler;
static uint32_t build = BUILD;
static uint64_t native_id, cells[24], result[4];
static int cell_count, view = 1;
static char last_line[512];

// ---- state of the game ----
static uint32_t weapon;
static int rounds = 30, max_rounds = 30, no_guid;
static float head = 1.50f;
static uint64_t on;      // hash of the one ped condition that holds
static uint32_t action;  // the action that is held
static WORD pad_buttons;

static uint8_t *ped, *part, *record, *objects, *table, *pools, *object_table, *object_pools, *weapon_part, *held, *def;
static void w32(uint8_t *p, uint32_t v) { memcpy(p, &v, 4); }
static void w64(uint8_t *p, uint64_t v) { memcpy(p, &v, 8); }
static uint8_t *heap(void) { return VirtualAlloc(NULL, 0x10000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE); }
static void component(uint8_t *t, uint8_t *p, int slot, int number, uint8_t *at)
{
    uint16_t place = 1;
    memcpy(t + (slot * 80 + number) * 2, &place, 2);
    w64(p + number * 16, (uint64_t)at - 0x3000), w64(p + number * 16 + 8, 0x3000);
}
static void make(void)
{
    image = VirtualAlloc(NULL, IMAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    uint8_t **all[] = { &ped, &part, &record, &objects, &table, &pools, &object_table, &object_pools, &weapon_part, &held, &def };
    for (int i = 0; i < 11; i++) *all[i] = heap();
    memset(table, 0xFF, 0x10000), memset(object_table, 0xFF, 0x10000);
    w64(image + 0xAB56E38, (uint64_t)ped), w32(ped + 0x9C, 0x60003);
    w32(image + 0xABBEECC, 80), w64(image + 0xABBEED8, (uint64_t)table), w64(image + 0xABBEEE8, (uint64_t)pools);
    w32(image + 0xABBE024, 80), w64(image + 0xABBE030, (uint64_t)object_table), w64(image + 0xABBE040, (uint64_t)object_pools);
    component(table, pools, 3, 0x19, part);
    component(object_table, object_pools, 5, 0x1D, weapon_part);
    w64(part + 0x88, (uint64_t)record);
    uint8_t *pool = heap();
    w64(image + 0xABBE2E8, (uint64_t)pool), w64(pool, (uint64_t)objects), w32(pool + 8, 0x200);
    w32(objects + 2 * 0x200 + 0x9C, 0x80005);
    w64(weapon_part + 0x1F08, (uint64_t)held), w64(held + 0x28, (uint64_t)def);
}
static void take(uint32_t hash) { weapon = hash, w32(def + 0x20, hash), w32(record + 0x18, hash ? 0x1540002 : 0x1FFFF); }

// ---- ViceHook ----
API void scriptRegister(HMODULE m, Entry e) { script_module = m, script_entry = e; }
API void scriptUnregister(HMODULE m) { if (m == script_module) script_entry = NULL; }
API void scriptWait(DWORD ms) { (void)ms; SwitchToFiber(main_fiber); }
API void drawText(const char *t, float x, float y, float size, uint32_t rgba, int align)
{
    (void)x, (void)size, (void)rgba, (void)align;
    if (strcmp(t, last_line)) printf("    screen (y %.3f): %s\n", y, t), snprintf(last_line, sizeof last_line, "%s", t);
}
API void drawRect(float x, float y, float w, float h, uint32_t rgba) { (void)x, (void)y, (void)w, (void)h, (void)rgba; }
API void showNotification(const char *t) { printf("    notification: %s\n", t); }
API void logLine(const char *t) { printf("    ViceHook.log: %s\n", t); }
API uint32_t getGameVersion(void) { return build; }
API uint32_t getHookVersion(void) { return 0x001100; }
API void *getGameBase(void) { return image; }
API int gameInView(void) { return view; }
API BOOL getPadState(uint8_t *out) { memset(out, 0, 12), memcpy(out, &pad_buttons, 2); return TRUE; }
API void nativeInit(uint64_t id) { native_id = id, cell_count = 0, memset(cells, 0, sizeof cells); }
API void nativePush64(uint64_t c) { if (cell_count < 24) cells[cell_count++] = c; }
API BOOL nativeExists(uint64_t id) { (void)id; return TRUE; }
API void unloadHandlerRegister(HMODULE m, Entry e) { (void)m; unload_handler = e; }

static void want(int n, int with_ped)
{
    if (cell_count != n) printf("ERROR: native %016llx: %d cells instead of %d\n", (unsigned long long)native_id, cell_count, n), exit(4);
    if (with_ped && (cells[0] != PED0 || cells[1] != PED1)) printf("ERROR: native %016llx: not the ped\n", (unsigned long long)native_id), exit(4);
}
static uint32_t joaat(const char *s)
{
    uint32_t h = 0;
    for (; *s; s++) h += (uint8_t)*s, h += h << 10, h ^= h >> 6;
    h += h << 3, h ^= h >> 11;
    return h + (h << 15);
}
// ---- clip dictionaries: a streaming module with a pool of slots, as clips.rs reads it ----
#define PRE "gameplay@combat@weapon@"
static uint8_t *pool_slots, *arena;
static int arena_used;
static struct { uint32_t hash; uint8_t *at; int asked, loaded, wait; } dicts[16];
static int dict_count, requested, released;
static int second_gun, far_gun, someone, friendly, relation, blocked, strike;
static float walk_speed;
static uint32_t weapon_clip, playing_dict, playing_clip; static DWORD playing_since;
#define CLIP_MS 400
static uint8_t *take_bytes(int n) { uint8_t *p = arena + arena_used; arena_used += (n + 15) & ~15; return p; }
static uint8_t *string(const char *t) { uint8_t *p = take_bytes((int)strlen(t) + 1); strcpy((char *)p, t); return p; }
// `readable` 0: it loads, but is not in the pool.
static uint8_t *dictionary(const char *name, int readable)
{
    uint8_t *d = take_bytes(0xB0), *map = take_bytes(7 * 8);
    w64(d + 0x38, (uint64_t)string(name)), w32(d + 0x40, (uint32_t)strlen(name) | (uint32_t)(strlen(name) + 1) << 16);
    w64(d + 0x48, (uint64_t)map), w32(d + 0x50, 7), w32(d + 0x68, joaat(name));
    dicts[dict_count].hash = joaat(name), dicts[dict_count++].at = readable ? d : NULL;
    return d;
}
static void entry(uint8_t *d, uint64_t key, uint8_t *value)
{
    uint8_t *node = take_bytes(24), *head = *(uint8_t **)(d + 0x48) + key % 7 * 8;
    w64(node, key), w64(node + 8, (uint64_t)value), memcpy(node + 16, head, 8), w64(head, (uint64_t)node);
}
static void clip(uint8_t *d, const char *path, const char *name)
{
    char full[300]; snprintf(full, sizeof full, "pack:/%s/%s.clip", path, name);
    uint8_t *c = take_bytes(0x80); float s = CLIP_MS / 1000.0f;
    w32(c + 0x20, 2), w64(c + 0x28, (uint64_t)string(full)), w32(c + 0x58, joaat(name)), memcpy(c + 0x78, &s, 4);
    entry(d, (uint64_t)joaat(path) << 32 | joaat(name), c);
}
static void make_dicts(void)
{
    arena = heap(), pool_slots = heap();
    uint8_t *module = heap();
    w64(image + 0x764AA10 + 0x43 * 8, (uint64_t)module);
    w32(module + 0x0C, 9), w32(module + 0x10, 512), w32(module + 0x30, 0x43), w64(module + 0x38, (uint64_t)pool_slots);
    w32(module + 0x40, 0x20), w32(module + 0x44, 512), w32(module + 0x48, 8), memcpy(module + 0x70, "zcd", 4);
    const char *n = PRE "autorifle@carbine_01@racking@loco@stand@rh";
    uint8_t *d = dictionary(n, 1);
    clip(d, n, "rack_b"), clip(d, n, "rack_a"), clip(d, n, "rack_c"), clip(d, n, "rack_a_face"), clip(d, n, "w_rack_a"), clip(d, n, "rack_attachmenthelper"), clip(d, n, "rack_a_fp"), entry(d, 0, take_bytes(0x80));
    n = PRE "autorifle@carbine_01@racking@loco@crouch@rh", d = dictionary(n, 1), clip(d, n, "crouch_rack");
    // Motions that refer to clips of another dictionary; no crouching one.
    d = dictionary(PRE "autorifle@assault_01@racking@loco@stand@rh", 1);
    uint8_t *m = take_bytes(0x80), *refs = take_bytes(32);
    w64(m + 0x30, (uint64_t)string("pack:/x/idle.motion")), w64(m + 0x60, (uint64_t)refs), w32(m + 0x68, 2);
    w32(refs + 8, joaat("other_rack")), w32(refs + 12, joaat("other@dictionary")), w32(refs + 24, joaat("other_rack_2")), w32(refs + 28, joaat("other@dictionary"));
    entry(d, 0x1234, m);
    d = dictionary("other@dictionary", 1), clip(d, "other@dictionary", "other_rack"), clip(d, "other@dictionary", "other_rack_2");
    dictionary(PRE "pistol@polymer_01@racking@loco@stand@rh", 0);
    n = PRE "shotgun@pumpaction_01@racking@loco@stand@rh", d = dictionary(n, 1), clip(d, n, "pump_rack");
}
static int find_dict(uint32_t hash) { for (int i = 0; i < dict_count; i++) if (dicts[i].hash == hash) return i; return -1; }
static int clip_plays(void)
{
    if (playing_dict && GetTickCount() - playing_since > CLIP_MS) playing_dict = 0;
    return playing_dict && playing_dict == (uint32_t)cells[2] && playing_clip == (uint32_t)cells[3];
}

static const uint64_t guid[2] = { 0xAAAA5555AAAA5555ull, 0x77 };
static uint64_t strange[64]; static int stranger;
API uint64_t *nativeCall(void)
{
    // A BOOL is only the low byte of the cell; the rest is filled to catch wider reads.
    const uint64_t dirt = 0xCDCDCDCDCDCDCD00ull;
    memset(result, 0, sizeof result);
    switch (native_id) {
    case 0x6471F11FF69D8A77: want(0, 0), result[0] = PED0, result[1] = PED1; break;
    case 0xBE0F39BFDF49C015: want(0, 0), result[0] = 0; break;                             // PLAYER_ID
    case 0x6A8DA5B50C5DE432: want(2, 0), result[0] = dirt | (action && cells[1] == action); break;
    case 0x46F61F889670BA90: case 0x5729033625EDA6F2: want(0, 0), result[0] = dirt | (on == native_id); break;
    case 0xB41E31626C906982: want(1, 0), result[0] = dirt | (on == native_id); break;
    case 0xBF3072E0CFFAE89E: printf("ERROR: not a control check in this build\n"), exit(4);
    case 0x7736AFC7CCE82124: want(3, 1), result[0] = dirt | (on == native_id); break;
    case 0xE2DA35F466854298: want(5, 1), result[0] = dirt | (on == native_id); break;
    case 0xA8DDB87144F9D4D4: case 0xED6A4B3D621CD89C: case 0xAC66D0CB3FDB7965: case 0xA7E3A4AAB81B1688:
    case 0x0E3B205C046D5EFD: case 0xB74019DCAC1734B0: case 0x0A8CF4A1EE838F2E: case 0xFF5F4068312543A6:
    case 0x4A3021953243129D: case 0x32F80E5ECB9E97D7: case 0x739BA6AEDB4EFF39: case 0xD3F03E97A81BA832:
    case 0xE890D75D3AD79003: case 0xE152AEA6B1DF64D3:
        want(2, 1), result[0] = dirt | (on == native_id); break;
    case 0xC498B5E24B6DE1D7: want(3, 1); if (!no_guid) memcpy((void *)cells[2], guid, 16); result[0] = dirt | !no_guid; break;
    case 0x767F0AE99870FF7A: want(4, 1); if (memcmp((void *)cells[3], guid, 16)) printf("ERROR: wrong guid\n"), exit(4); *(int32_t *)cells[2] = rounds, result[0] = dirt | 1; break;
    case 0x5C09919CEC2DCB5D: want(2, 1), result[0] = 3; break;
    case 0x8110F5FB7875F2D7: want(2, 0); if (cells[0] != 3 || memcmp((void *)cells[1], guid, 16)) printf("ERROR: wrong item\n"), exit(4); result[0] = max_rounds; break;
    case 0x15769D055C723003: want(3, 1), result[0] = max_rounds; break;
    case 0xAE6600DA1235EB35: want(1, 0), result[0] = 0xFFFFFFFF33431399ull; break;         // GROUP_SHOTGUN
    case 0x3893EDB145357016: want(3, 1), result[0] = cells[2] == joaat("skel_head") ? 7 : cells[2] == joaat("skel_l_foot") ? 8 : cells[2] == joaat("skel_r_foot") ? 9 : 10; break;
    case 0xCB97E35A7D305AF1: {
        want(3, 1); float t = GetTickCount() / 100.0f, v[4] = { cells[2] == 8 ? 0.3f * sinf(t) : 0, 1, 10 + (cells[2] == 7 ? head : 0) + (cells[2] == 10 ? 1 : 0), 0 };
        memcpy(result, v, 16); break;
    }
    case 0x650F4A03C4C6F56C: want(3, 1); if (cells[2] > 17) printf("ERROR: attach point\n"), exit(4); if (!cells[2]) result[0] = GUN0, result[1] = GUN1; else if (cells[2] == (uint64_t)second_gun) result[0] = GUN0 + 1, result[1] = GUN1; break;
    case 0xECDA45FE2912BC38: want(2, 1); break;
    case 0x6C660BB25792A0F9: { want(3, 0); float v[4] = { 0, 1, cells[0] == GUN0 ? 20 : second_gun == 9 && far_gun ? 13 : 11, 0 }; memcpy(result, v, 16); break; }
    case 0xED6802C6E75C1611: want(2, 1); if (someone == 2) result[0] = GUN0 + 1, result[1] = GUN1; break;
    case 0x58807E9B3CC54789: want(10, 0); if (someone == 1) { uint64_t *out = (uint64_t *)cells[5]; out[0] = GUN0 + 1, out[1] = GUN1; result[0] = 1; } break;
    case 0x0667F0282335E6E2: want(4, 1); result[0] = strike == 2 || (strike == 1 && cells[2]); break;
    case 0xD225B15A307E896E: want(2, 0); result[0] = 0; break;
    case 0x5C8A0210F5D85AB9: want(2, 0); result[0] = 1; break;
    case 0x3FC6097E26843D85: want(6, 1); result[0] = friendly; break;
    case 0xF1508EDE145A52C5: want(4, 0); if (cells[0] != GUN0 + 1) printf("ERROR: relationship asked the wrong way\n"), exit(4); result[0] = relation; break;
    case 0x17E941E849DD4541: want(3, 0); result[0] = blocked; break;
    case 0x5ACC207E04945AEF: want(2, 1), memcpy(result, &walk_speed, 4); break;
    case 0xD1F0E9882BD42914: want(2, 0), result[0] = dirt | ((cells[0] == GUN0 || cells[0] == GUN0 + 1) && cells[1] == GUN1); break;
    case 0x376D4AEC811ACEE7: want(3, 1), result[0] = dirt | (cells[2] == 48 || (head < 1.2f && cells[2] == 777)); break;
    case 0x25561F473062A7F5: want(3, 1), result[0] = dirt; break;
    case 0xF280EAF2AC80BB34: want(1, 0), result[0] = dirt | (find_dict((uint32_t)cells[0]) >= 0); break;
    case 0xCDE06B4B579D5D52: { want(1, 0); int i = find_dict((uint32_t)cells[0]); if (i >= 0 && !dicts[i].asked) dicts[i].asked = 1, dicts[i].wait = 4, requested++; break; }
    case 0xFF64BF35D8009017: {
        want(1, 0); int i = find_dict((uint32_t)cells[0]);
        if (i >= 0 && dicts[i].asked && !dicts[i].loaded && --dicts[i].wait <= 0) dicts[i].loaded = 1, w64(pool_slots + (i + 3) * 0x20, (uint64_t)dicts[i].at);
        result[0] = dirt | (i >= 0 && dicts[i].loaded); break;
    }
    case 0xAC5CC2B9B89CEBAF: { want(1, 0); int i = find_dict((uint32_t)cells[0]); if (i < 0 || !dicts[i].asked) printf("ERROR: released twice\n"), exit(4); dicts[i].asked = dicts[i].loaded = 0, w64(pool_slots + (i + 3) * 0x20, 0), released++; break; }
    case 0xB818030E885E113A: {
        if (cells[0] == GUN0) {
            const uint32_t *q = (const uint32_t *)cells[2];
            want(3, 0), printf("    weapon plays %08x of %08x\n", q[3], q[2]);
            if (q[14] || q[15]) printf("ERROR: flags for the weapon\n"), exit(4);
            weapon_clip = q[3]; break;
        }
        want(3, 1); const uint8_t *p = (const uint8_t *)cells[2]; float f[9]; memcpy(f, p + 0x10, 16); uint32_t u[2]; memcpy(u, p + 8, 8);
        float over; memcpy(&over, p + 0x50, 4); int i = find_dict(u[0]);
        if (i < 0 || !dicts[i].loaded) printf("ERROR: played from a dictionary that is not loaded\n"), exit(4);
        if (f[0] != 0 || f[1] != 1 || f[2] != 1 || *(int32_t *)(p + 0x28) != -1 || *(uint64_t *)(p + 0x38) != 0 || *(uint64_t *)(p + 0x40) != 0x80011 || *(uint64_t *)(p + 0x48) != (weapon == 0x362C337E ? 0x10000 : weapon == 0xF6F083A9 ? 0 : 0x8000) || *(uint32_t *)(p + 0x1C) != (weapon == 0xF6F083A9 ? joaat("bonemask_head_neck_and_arms") : 0) || over != -1 || p[0x88]) printf("ERROR: wrong parameters\n"), exit(4);
        printf("    plays %08x of %08x\n", u[1], u[0]);
        // A name that was only guessed does not run.
        if (dicts[i].at) playing_dict = u[0], playing_clip = u[1], playing_since = GetTickCount();
        break;
    }
    case 0x593B6EB7211B62A3: if (cells[0] == GUN0) { want(5, 0), result[0] = dirt | (weapon_clip == (uint32_t)cells[3]); break; } want(5, 1), result[0] = dirt | ((cells[4] & 1) && clip_plays()); break;
    case 0x61D7758C9D8ADFC7: { want(4, 1); float t = clip_plays() ? (GetTickCount() - playing_since) / (float)CLIP_MS : 0; memcpy(result, &t, 4); break; }
    case 0x2BF15FF56800C95E: case 0x79216EA6879A6E26: if (cells[0] == GUN0) { want(5, 0), weapon_clip = 0, printf("    weapon stopped\n"); break; } want(5, 1); if (clip_plays()) playing_dict = 0, printf("    stopped by the native\n"); break;
    default: {
        // Anything else: reported once, answered with 0.
        int i = 0;
        while (i < stranger && strange[i] != native_id) i++;
        if (i == stranger && stranger < 64) {
            strange[stranger++] = native_id;
            printf("    native %016llx, %d cells\n", (unsigned long long)native_id, cell_count);
        }
    }
    }
    return result;
}

static void CALLBACK fiber(void *entry) { ((Entry)entry)(); }
static void frames(int n)
{
    while (n-- > 0 && script_entry) {
        if (!script_fiber) script_fiber = CreateFiber(0, fiber, script_entry);
        SwitchToFiber(script_fiber);
        Sleep(5);
    }
}
static void load(const char *plugin)
{
    HMODULE m = LoadLibraryA(plugin);
    Entry on_load = m ? (Entry)(void *)GetProcAddress(m, "ViceHookOnLoad") : NULL;
    if (!on_load) printf("ERROR: not loaded: %lu\n", GetLastError()), exit(2);
    on_load();
    if (script_module != m || !script_entry || !unload_handler) printf("ERROR: not registered\n"), exit(2);
}
static void unload(const char *plugin)
{
    HMODULE m = script_module;
    unload_handler();
    frames(1); // the fibre may run once more
    script_entry = NULL, unload_handler = NULL;
    if (script_fiber) DeleteFiber(script_fiber), script_fiber = NULL;
    FreeLibrary(m);
    for (int i = 0; i < 100 && GetModuleHandleA(plugin); i++) Sleep(20);
    printf("case: %s\n", GetModuleHandleA(plugin) ? "ERROR: still loaded" : "unloaded");
}
static void tap(int down_frames)
{
    last_line[0] = 0;
    action = joaat("input_reload"), frames(down_frames), action = 0, frames(6);
}
static void begin(const char *name) { printf("case: %s\n", name); }

API int run(int argc, char **argv)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc > 2) build = strtoul(argv[2], NULL, 0);
    main_fiber = ConvertThreadToFiber(NULL);
    make(), make_dicts(), take(0x298D4E30);
    { FILE *t = fopen("ChamberCheckOnDemand.ini", "w"); fputs("[ChamberCheckOnDemand]\nTest = 1\nPadButton = LB+Down\n[Experimental]\nMoreland850 = 1\n", t), fclose(t); }
    load(argv[1]);
    frames(5);
    if (build != BUILD) { unload(argv[1]); return 0; }

    begin("carbine, full"), tap(5), frames(120);
    for (int i = 0; i < 3; i++) begin("carbine, next clip"), tap(5), frames(120);
    begin("carbine, pressed again while it plays"), tap(5), frames(5), tap(5), frames(120);
    begin("carbine, crouching, 31/30"), head = 1.0f, rounds = 31, tap(5), frames(120), head = 1.5f, rounds = 30;
    begin("magazine not full"), rounds = 12, tap(5), rounds = 30;
    begin("magazine unreadable"), no_guid = 1, tap(5), no_guid = 0;
    begin("a weapon in each hand"), second_gun = 1, tap(5), second_gun = 0;
    begin("a rifle in the left hand"), second_gun = 9, tap(5);
    begin("a rifle on the back"), far_gun = 1, tap(5), frames(120), second_gun = far_gun = 0;
    begin("a second weapon while it plays"), tap(5), frames(5), second_gun = 1, frames(10), second_gun = 0;
    begin("capacity unknown"), max_rounds = 0, tap(80);
    begin("capacity unknown, the game reloads"), action = joaat("input_reload"), frames(5), on = 0x739BA6AEDB4EFF39, frames(20), on = 0, action = 0, frames(60), max_rounds = 30;
    begin("held button"), tap(90);
    begin("no weapon"), take(0), tap(5);
    begin("sniper rifle"), take(0xF6F083A9), tap(5), frames(120);
    begin("rifle of another type"), take(0x01B42DD9), tap(5), frames(120);
    begin("submachine gun, off"), take(0x5EA6E528), tap(5);
    begin("unknown weapon, group shotgun"), take(0x11112222), tap(5);
    static const struct { uint32_t hash; const char *name; } guns[] = { { 0x5DD5E66D, "assault" }, { 0x362C337E, "pistol" }, { 0xF238661C, "pump" }, { 0x1FEF3CBD, "launcher" } };
    for (int i = 0; i < 4; i++) begin(guns[i].name), take(guns[i].hash), pad_buttons = 0x102, frames(3), pad_buttons = 0, frames(90);
    take(0x298D4E30);
    begin("out of view"), view = 0, pad_buttons = 0x102, frames(3), view = 1, frames(3), pad_buttons = 0, frames(3);
    static const struct { uint64_t hash; const char *name; } stops[] = {
        { 0x4A3021953243129D, "aiming" }, { 0x46F61F889670BA90, "aim camera" }, { 0xB41E31626C906982, "free aim" }, { 0x32F80E5ECB9E97D7, "shooting" },
        { 0x739BA6AEDB4EFF39, "reloading" }, { 0xE890D75D3AD79003, "running" }, { 0xD3F03E97A81BA832, "sprinting" }, { 0xE2DA35F466854298, "vehicle" },
        { 0xA8DDB87144F9D4D4, "entering" }, { 0xED6A4B3D621CD89C, "swimming" }, { 0x5729033625EDA6F2, "cutscene" }, { 0xA7E3A4AAB81B1688, "ragdoll" }, { 0x7736AFC7CCE82124, "dead" },
    };
    for (unsigned i = 0; i < sizeof stops / sizeof *stops; i++) {
        printf("case: refused and interrupted by %s\n", stops[i].name), last_line[0] = 0;
        on = stops[i].hash, tap(5), on = 0, frames(3);
        last_line[0] = 0, tap(5), on = stops[i].hash, frames(2), on = 0, frames(3);
    }
    begin("a person nearby, no fight"), someone = 1, tap(5), frames(80);
    begin("a person nearby, a fight begins"), tap(5), frames(5), on = 0xE152AEA6B1DF64D3, frames(60), on = 0;
    frames(400);
    begin("a melee target, a fight begins"), someone = 2, tap(5), frames(5), on = 0xE152AEA6B1DF64D3, frames(60), on = 0, someone = 0;
    frames(400);
    begin("a fight begins while it plays"), tap(5), frames(5), on = 0xE152AEA6B1DF64D3, frames(10), on = 0;
    frames(400);
    begin("a press at someone while it plays"), tap(5), frames(5), someone = 1, tap(5), frames(60), someone = 0;
    begin("an object is kicked"), tap(5), frames(3), strike = 1, frames(60), strike = 0;
    frames(400);
    begin("a press during a strike"), strike = 2, frames(3), tap(5), frames(60), strike = 0;
    begin("a press just after a strike"), tap(5);
    begin("a press some time after a strike"), frames(400), tap(5), frames(100);
    begin("a pause while it plays"), tap(5), frames(3), Sleep(3500), frames(40);
    begin("an object as the target is kicked"), someone = 2, tap(5), frames(3), strike = 1, frames(60), strike = someone = 0;
    frames(400);
    frames(100);
    someone = 1;
    begin("a friend nearby"), friendly = 1, tap(5), frames(60), friendly = 0;
    begin("someone on good terms nearby"), relation = 2, tap(5), frames(60), relation = 0;
    begin("someone blocked as a target nearby"), blocked = 1, tap(5), frames(60), blocked = 0;
    begin("a stranger nearby"), relation = 3, tap(5), frames(5), on = 0xE152AEA6B1DF64D3, frames(60), on = 0, relation = 0;
    frames(400);
    someone = 0;
    walk_speed = 2.5f;
    begin("a rifle in a fast walk"), tap(5), frames(100);
    walk_speed = 0;
    begin("melee prevents the start"), on = 0xE152AEA6B1DF64D3, tap(5), on = 0;
    frames(400);
    begin("interrupted by the aim button"), tap(5), action = joaat("input_aim"), frames(2), action = 0, frames(3);
    begin("interrupted by the attack button"), tap(5), action = joaat("input_attack"), frames(2), action = 0, frames(3);
    begin("interrupted by another weapon"), tap(5), take(0x5DD5E66D), frames(3), take(0x298D4E30);
    begin("reload while playing"), tap(5), unload(argv[1]), load(argv[1]), frames(5), tap(5);
    begin("in turn and a chosen one, not in test mode");
    FILE *g = fopen("ChamberCheckOnDemand.ini", "w"); fputs("[ChamberCheckOnDemand]\nTest = 0\nMoreland850 = 1\nClipPump = pump_rack\n", g), fclose(g);
    frames(450);
    for (int i = 0; i < 2; i++) tap(5), frames(120);
    take(0xF238661C), tap(5), frames(120), take(0x298D4E30);
    begin("the ini switches the mod off");
    FILE *f = fopen("ChamberCheckOnDemand.ini", "w"); fputs("[ChamberCheckOnDemand]\nEnabled = 0\nKey = banana\n", f), fclose(f);
    frames(450), tap(5);
    unload(argv[1]);
    printf("dictionaries: %d requested, %d released\nend\n", requested, released);
    return 0;
}
BOOL WINAPI DllMain(HINSTANCE h, DWORD why, void *r) { (void)h, (void)why, (void)r; return TRUE; }
