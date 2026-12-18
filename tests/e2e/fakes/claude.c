// A fake Claude Code for the end-to-end tests and the demo session.
//
// The binary is named `claude`, so /proc and zellij see `claude`, like the
// real one. It never talks to the network. It:
//   - registers in $HOME/.claude/sessions/<pid>.json, like Claude Code does,
//   - appends one line per start, per answer, and per other key typed
//     into it, to $FAKE_CLAUDE_LOG,
//   - plays a scene: a title, a state for zellij (OSC 7501), subagents,
//     some lines of text, and maybe a permission dialog,
//   - on SIGUSR1, plays a cue: $FAKE_CLAUDE_CUES/<session>, a short scene
//     with state, kind, msg and line keys. Its lines go under the ones on
//     screen. With dialog, body, question, choice or panel keys, the cue
//     draws the whole screen again, with a dialog a digit answers. The demo
//     uses cues to change an agent's state live,
//   - waits until it gets a signal, then removes its registry file.
//
// The scene comes from `--fake-scene <file>`. Without one, it shows a short
// welcome with its folder, and the conversation it resumes, if any.
//
// Scene file: one `key value` per line. Lines starting with # are skipped.
//   session <id>        the conversation id for the registry
//   title <text>        the terminal title (OSC 0), which zellij shows
//   state <state>       idle, working, done, blocked or error
//   kind <kind>         for blocked: permission, question or auth
//   msg <text>          why, as zellij shows it
//   task <id> <title>   a subagent that works
//   line <text>         a line of text on screen ("line" alone: empty line)
//   dialog <title>      starts a permission dialog with this title
//   body <text>         a line of the command the dialog asks about
//   question <text>     the question of the dialog
//   choice <text>       one numbered choice
//   panel <text>        a side panel on the right, like the one `/diff`
//                       opens: a `│` at the end of every row, and this
//                       text after it on the first row
//   name <text>         the session's name, like `claude -n` gives it:
//                       Claude Code 2.1.346 then draws a `─` rule with the
//                       name on its right under the dialog. Without a
//                       dialog, the fake then draws the input box too, with
//                       that rule on top
// A dialog is drawn last. A digit key answers it.
#include <errno.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#define MAX_LINES 256
#define MAX_TEXT 512

static char registry[2048];
static const char *log_path;

// The column of the side panel's `│`, and the panel's text ("" for none).
#define PANEL_COLUMN 90
static char panel[MAX_TEXT];

// The scene on screen. A cue with a dialog changes it, then draws it again.
static char lines[MAX_LINES][MAX_TEXT], choices[16][MAX_TEXT], body[16][MAX_TEXT];
static char state[32] = "idle", kind[32] = "", msg[MAX_TEXT] = "", dialog[MAX_TEXT] = "",
            question[MAX_TEXT] = "", name[MAX_TEXT] = "";
static int nlines = 0, nchoices = 0, nbody = 0;

// Rows drawn since the top of the screen.
static int drawn = 0;

// Print one row of the screen. With a side panel, pad it to the panel's
// column and draw the divider, then the panel's text on the first row.
static void row(const char *fmt, ...) {
    char text[MAX_TEXT * 2];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(text, sizeof text, fmt, ap);
    va_end(ap);
    fputs(text, stdout);
    if (panel[0]) {
        // Display width: every character the scenes use is one column wide.
        int width = 0;
        for (const char *c = text; *c; c++) width += (*c & 0xC0) != 0x80;
        for (; width < PANEL_COLUMN; width++) putchar(' ');
        printf("\xe2\x94\x82%s", drawn == 0 ? panel : "");
    }
    fputs("\r\n", stdout);
    drawn++;
}

static void cleanup(void) {
    if (registry[0]) unlink(registry);
}

static void on_signal(int sig) {
    (void)sig;
    cleanup();
    _exit(0);
}

static volatile sig_atomic_t cue_due = 0;

static void on_cue(int sig) {
    (void)sig;
    cue_due = 1;
}

static void b64(const char *in, char *out, size_t cap) {
    static const char t[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t n = strlen(in), o = 0;
    for (size_t i = 0; i < n && o + 5 < cap; i += 3) {
        unsigned v = (unsigned char)in[i] << 16;
        if (i + 1 < n) v |= (unsigned char)in[i + 1] << 8;
        if (i + 2 < n) v |= (unsigned char)in[i + 2];
        out[o++] = t[(v >> 18) & 63];
        out[o++] = t[(v >> 12) & 63];
        out[o++] = i + 1 < n ? t[(v >> 6) & 63] : '=';
        out[o++] = i + 2 < n ? t[v & 63] : '=';
    }
    out[o] = 0;
}

// Tell zellij the state of this program, or of one of its subagents.
static void report(const char *state, const char *kind, const char *msg, const char *id,
                   const char *title) {
    char m[MAX_TEXT * 2] = "", t[MAX_TEXT * 2] = "";
    printf("\033]7501;state=%s:app=claude-code", state);
    if (kind && *kind) printf(":kind=%s", kind);
    if (id && *id) printf(":id=%s", id);
    if (title && *title) {
        b64(title, t, sizeof t);
        printf(":title=%s", t);
    }
    if (msg && *msg) {
        b64(msg, m, sizeof m);
        printf(":msg=%s", m);
    }
    printf("\033\\");
    fflush(stdout);
}

static void draw_dialog(void);
static void draw_input_box(void);

// Draw the scene on a clean screen: its lines, then its dialog, and tell
// zellij its state.
static void draw(void) {
    // Back to the top, then erase down. A full clear would move the old
    // screen to the scrollback, and zellij would show a scroll count.
    printf("\033[H\033[J");
    drawn = 0;
    for (int i = 0; i < nlines; i++) row("%s", lines[i]);
    if (dialog[0]) draw_dialog();
    else if (name[0]) draw_input_box();
    // Like Claude Code's, the side panel goes down to the bottom of the pane.
    struct winsize ws;
    if (panel[0] && ioctl(1, TIOCGWINSZ, &ws) == 0)
        while (drawn < ws.ws_row - 1) row("");
    if (dialog[0])
        report("blocked", kind[0] ? kind : "permission", msg[0] ? msg : "permission prompt",
               NULL, NULL);
    else
        report(state, kind, msg, NULL, NULL);
    fflush(stdout);
}

// Draw a rule of U+2500 across the whole pane like Claude Code's, or up to
// the side panel. With `text`, the session's name, it ends with it like a
// named session's rule: "──── name ─".
static void draw_rule(const char *text) {
    struct winsize ws;
    int width = panel[0] ? PANEL_COLUMN
                : ioctl(1, TIOCGWINSZ, &ws) == 0 && ws.ws_col > 0 ? ws.ws_col : 60;
    int len = 0;
    if (text[0]) {
        for (const char *c = text; *c; c++) len += (*c & 0xC0) != 0x80;
        len += 3;
    }
    if (panel[0]) {
        // row() pads to the panel and draws its divider.
        char rule[PANEL_COLUMN * 3 + 1] = "";
        for (int i = 0; i < width - len; i++) strcat(rule, "\xe2\x94\x80");
        if (text[0]) row("%s %s \xe2\x94\x80", rule, text);
        else row("%s", rule);
        return;
    }
    for (int i = 0; i < width - len; i++) printf("\xe2\x94\x80");
    if (text[0]) printf(" %s \xe2\x94\x80", text);
    printf("\r\n");
    drawn++;
}

// Draw the dialog under the lines.
static void draw_dialog(void) {
    row("");
    // A short rule over an empty line reads as an underline.
    draw_rule("");
    row(" %s", dialog);
    row("");
    for (int i = 0; i < nbody; i++) row("   %s", body[i]);
    if (nbody) row("");
    if (question[0]) row(" %s", question);
    for (int i = 0; i < nchoices; i++)
        row(" %s %d. %s", i ? " " : "\xe2\x9d\xaf", i + 1, choices[i]);
    row("");
    // Claude Code 2.1.341 and newer. Older ones start it with "Esc to cancel".
    row(" tab to amend \xc2\xb7 ctrl+x r to report unwanted prompt \xc2\xb7 esc to cancel");
    // A named session gets a rule with its name under the dialog.
    if (name[0]) draw_rule(name);
}

// Draw the input box of a named session under the lines, like Claude Code
// 2.1.346: the rule with the name, the prompt, a rule, then status lines.
static void draw_input_box(void) {
    row("");
    draw_rule(name);
    row("\xe2\x9d\xaf ");
    draw_rule("");
    row("  fake-user@fake-host: project [Fake model]");
    row("  \xe2\x8f\xb5\xe2\x8f\xb5 fake status line");
}

static void logf_line(const char *fmt, const char *a, const char *b) {
    if (!log_path || !*log_path) return;
    FILE *f = fopen(log_path, "a");
    if (!f) return;
    fprintf(f, "pid=%d ", getpid());
    fprintf(f, fmt, a, b);
    fputc('\n', f);
    fclose(f);
}

// Field 22 of /proc/self/stat: when this process started, in clock ticks.
static void proc_start(char *out, size_t cap) {
    char stat[4096] = {0};
    out[0] = 0;
    FILE *f = fopen("/proc/self/stat", "r");
    if (!f) return;
    size_t n = fread(stat, 1, sizeof stat - 1, f);
    fclose(f);
    stat[n] = 0;
    char *p = strrchr(stat, ')');
    if (!p) return;
    p += 2;  // the state, field 3
    for (int field = 3; field < 22 && p; field++) {
        p = strchr(p, ' ');
        if (p) p++;
    }
    if (p) sscanf(p, "%31s", out);
    (void)cap;
}

static void register_session(const char *sid, const char *cwd) {
    const char *home = getenv("HOME");
    char start[32];
    if (!home) return;
    proc_start(start, sizeof start);
    snprintf(registry, sizeof registry, "%s/.claude/sessions/%d.json", home, getpid());
    FILE *f = fopen(registry, "w");
    if (!f) {
        registry[0] = 0;
        return;
    }
    fprintf(f,
            "{\"pid\":%d,\"sessionId\":\"%s\",\"cwd\":\"%s\",\"kind\":\"interactive\","
            "\"startedAt\":%ld000,\"procStart\":\"%s\"}\n",
            getpid(), sid, cwd, (long)time(NULL), start);
    fclose(f);
}

// Play the cue file of this session, then remove it.
static void play_cue(const char *sid) {
    const char *dir = getenv("FAKE_CLAUDE_CUES");
    char path[2048], buf[MAX_TEXT + 32];
    char cue_state[32] = "", cue_kind[32] = "", cue_msg[MAX_TEXT] = "";
    static char cue_lines[MAX_LINES][MAX_TEXT];
    int ncue_lines = 0, redraw = 0;
    if (!dir || !*dir || !*sid) return;
    snprintf(path, sizeof path, "%s/%s", dir, sid);
    FILE *f = fopen(path, "r");
    if (!f) return;
    while (fgets(buf, sizeof buf, f)) {
        buf[strcspn(buf, "\n")] = 0;
        if (buf[0] == '#' || !buf[0]) continue;
        char *val = strchr(buf, ' ');
        if (val) *val++ = 0; else val = "";
        if (!strcmp(buf, "state")) snprintf(cue_state, sizeof cue_state, "%s", val);
        else if (!strcmp(buf, "kind")) snprintf(cue_kind, sizeof cue_kind, "%s", val);
        else if (!strcmp(buf, "msg")) snprintf(cue_msg, sizeof cue_msg, "%s", val);
        else if (!strcmp(buf, "line") && ncue_lines < MAX_LINES)
            snprintf(cue_lines[ncue_lines++], MAX_TEXT, "%s", val);
        else if (!strcmp(buf, "panel")) {
            snprintf(panel, sizeof panel, "%s", val);
            redraw = 1;
        } else if (!strcmp(buf, "dialog")) {
            snprintf(dialog, sizeof dialog, "%s", val);
            question[0] = 0;
            nbody = nchoices = 0;
            redraw = 1;
        } else if (!strcmp(buf, "question")) snprintf(question, sizeof question, "%s", val);
        else if (!strcmp(buf, "body") && nbody < 16) snprintf(body[nbody++], MAX_TEXT, "%s", val);
        else if (!strcmp(buf, "choice") && nchoices < 16)
            snprintf(choices[nchoices++], MAX_TEXT, "%s", val);
    }
    fclose(f);
    unlink(path);
    // The cue's lines become part of the scene, for a later redraw.
    for (int i = 0; i < ncue_lines && nlines < MAX_LINES; i++)
        memcpy(lines[nlines++], cue_lines[i], MAX_TEXT);
    if (cue_state[0]) {
        snprintf(state, sizeof state, "%s", cue_state);
        snprintf(kind, sizeof kind, "%s", cue_kind);
        snprintf(msg, sizeof msg, "%s", cue_msg);
    }
    if (redraw) {
        draw();
    } else {
        for (int i = 0; i < ncue_lines; i++) row("%s", cue_lines[i]);
        if (cue_state[0]) report(state, kind, msg, NULL, NULL);
        fflush(stdout);
    }
    logf_line("cue %s %s", sid, cue_state);
}

int main(int argc, char **argv) {
    const char *scene = NULL, *resume = NULL;
    for (int i = 1; i + 1 < argc; i++) {
        if (!strcmp(argv[i], "--fake-scene")) scene = argv[i + 1];
        if (!strcmp(argv[i], "--resume")) resume = argv[i + 1];
    }
    log_path = getenv("FAKE_CLAUDE_LOG");
    signal(SIGTERM, on_signal);
    signal(SIGHUP, on_signal);
    signal(SIGINT, on_signal);
    // No SA_RESTART: a cue must wake the read below.
    struct sigaction cue_action = {0};
    cue_action.sa_handler = on_cue;
    sigemptyset(&cue_action.sa_mask);
    sigaction(SIGUSR1, &cue_action, NULL);
    atexit(cleanup);

    char cwd[1024] = "?";
    if (!getcwd(cwd, sizeof cwd)) strcpy(cwd, "?");
    char args[2048] = "";
    for (int i = 0; i < argc; i++) {
        size_t used = strlen(args);
        snprintf(args + used, sizeof args - used, "%s[%s]", i ? " " : "", argv[i]);
    }
    logf_line("start cwd=%s argv=%s", cwd, args);

    static char tasks[16][2][MAX_TEXT];
    char sid[256] = "", title[MAX_TEXT] = "";
    int ntasks = 0;

    if (scene) {
        FILE *f = fopen(scene, "r");
        char buf[MAX_TEXT + 32];
        while (f && fgets(buf, sizeof buf, f)) {
            buf[strcspn(buf, "\n")] = 0;
            if (buf[0] == '#' || !buf[0]) continue;
            char *val = strchr(buf, ' ');
            if (val) *val++ = 0; else val = "";
            if (!strcmp(buf, "session")) snprintf(sid, sizeof sid, "%s", val);
            else if (!strcmp(buf, "title")) snprintf(title, sizeof title, "%s", val);
            else if (!strcmp(buf, "state")) snprintf(state, sizeof state, "%s", val);
            else if (!strcmp(buf, "kind")) snprintf(kind, sizeof kind, "%s", val);
            else if (!strcmp(buf, "msg")) snprintf(msg, sizeof msg, "%s", val);
            else if (!strcmp(buf, "dialog")) snprintf(dialog, sizeof dialog, "%s", val);
            else if (!strcmp(buf, "question")) snprintf(question, sizeof question, "%s", val);
            else if (!strcmp(buf, "panel")) snprintf(panel, sizeof panel, "%s", val);
            else if (!strcmp(buf, "name")) snprintf(name, sizeof name, "%s", val);
            else if (!strcmp(buf, "line") && nlines < MAX_LINES)
                snprintf(lines[nlines++], MAX_TEXT, "%s", val);
            else if (!strcmp(buf, "body") && nbody < 16)
                snprintf(body[nbody++], MAX_TEXT, "%s", val);
            else if (!strcmp(buf, "choice") && nchoices < 16)
                snprintf(choices[nchoices++], MAX_TEXT, "%s", val);
            else if (!strcmp(buf, "task") && ntasks < 16) {
                char *t = strchr(val, ' ');
                if (t) *t++ = 0; else t = "";
                snprintf(tasks[ntasks][0], MAX_TEXT, "%s", val);
                snprintf(tasks[ntasks][1], MAX_TEXT, "%s", t);
                ntasks++;
            }
        }
        if (f) fclose(f);
    } else {
        snprintf(lines[nlines++], MAX_TEXT, " \xe2\x9c\xbb Claude Code");
        snprintf(lines[nlines++], MAX_TEXT, "   cwd: %s", cwd);
        if (resume) snprintf(lines[nlines++], MAX_TEXT, "   resumed conversation %s", resume);
        else snprintf(lines[nlines++], MAX_TEXT, "   new conversation");
        snprintf(lines[nlines++], MAX_TEXT, "%s", "");
        snprintf(lines[nlines++], MAX_TEXT, " > ");
    }
    if (!sid[0]) {
        if (resume) snprintf(sid, sizeof sid, "%s", resume);
        else snprintf(sid, sizeof sid, "new-%d", getpid());
    }
    register_session(sid, cwd);

    // Claude Code hides the terminal cursor. So does this fake, so a demo
    // clip shows no stray block under its text.
    printf("\033[?25l");
    if (title[0]) printf("\033]0;%s\007", title);
    for (int i = 0; i < ntasks; i++) report("working", NULL, NULL, tasks[i][0], tasks[i][1]);
    draw();

    // Raw keys, so one digit answers the dialog without Enter.
    struct termios old, raw;
    int tty = tcgetattr(0, &old) == 0;
    if (tty) {
        raw = old;
        raw.c_lflag &= ~(ICANON | ECHO);
        raw.c_cc[VMIN] = 1;
        raw.c_cc[VTIME] = 0;
        tcsetattr(0, TCSANOW, &raw);
    }
    for (;;) {
        char c;
        ssize_t n = read(0, &c, 1);
        if (cue_due) {
            cue_due = 0;
            play_cue(sid);
        }
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            // No terminal to read: just wait for a signal.
            for (;;) {
                pause();
                if (cue_due) {
                    cue_due = 0;
                    play_cue(sid);
                }
            }
        }
        if (dialog[0] && c >= '1' && c < '1' + nchoices) {
            int k = c - '1';
            char number[8];
            snprintf(number, sizeof number, "%d", k + 1);
            logf_line("answered %s %s", number, choices[k]);
            // Draw the screen again, without the dialog.
            dialog[0] = 0;
            const char *after[] = {"", "  \xe2\x8e\xbf  ", "", " \xe2\x97\x8f Working\xe2\x80\xa6"};
            for (int i = 0; i < 4 && nlines < MAX_LINES; i++)
                snprintf(lines[nlines++], MAX_TEXT, "%s%s", after[i], i == 1 ? choices[k] : "");
            snprintf(state, sizeof state, "working");
            kind[0] = 0;
            snprintf(msg, sizeof msg, "Running the command");
            draw();
        } else {
            // Any other key, as hex: a test can check that nothing typed
            // into this pane.
            char hex[8];
            snprintf(hex, sizeof hex, "%02x", (unsigned char)c);
            logf_line("typed %s%s", hex, "");
        }
    }
}
