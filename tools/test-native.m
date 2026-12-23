// Compile with AppKit, QuartzCore, UserNotifications and ServiceManagement.
#import "../native/macos/App.m"
#include <assert.h>

static NSDictionary *last;
static int recentRequests, actionCount;
static void receive(const void *context, const uint8_t *bytes, size_t len) {
    last = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:len]
                                           options:0
                                             error:NULL];
    if ([last[@"type"] isEqual:@"recent"])
        recentRequests++;
    if ([last[@"type"] isEqual:@"action"])
        actionCount++;
    // boolValue also accepts 0/1, but serde expects actual JSON booleans.
    for (NSString *key in @[
             @"active", @"visible", @"stack", @"unread", @"read", @"pinned", @"enabled", @"island", @"follow",
             @"login", @"sound", @"redact", @"quiet.enabled"
         ]) {
        id flag = [last valueForKeyPath:key];
        if (flag && CFGetTypeID((__bridge CFTypeRef)flag) != CFBooleanGetTypeID()) {
            NSLog(@"Invalid boolean in %@.%@", last[@"type"], key);
            abort();
        }
    }
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        MDNApp *app = [MDNApp new];
        app.post = receive;
        app.status = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
        [app updateTray:@{}];
        NSMenuItem *quit = [app.status.menu itemWithTitle:@"退出"];
        assert(quit.tag == 7 && [quit.keyEquivalent isEqual:@"q"]);
        NSDictionary *card = @{
            @"id" : @"one",
            @"revision" : @"current",
            @"title" : @"部署",
            @"body" : @"检查通过",
            @"detail" : @"测试",
            @"markdown" : @"**检查通过**",
            @"time" : @"12:00",
            @"group" : @"CI",
            @"state" : @"running",
            @"actions" : @[
                @{@"index" : @0,
                  @"label" : @"打开",
                  @"options" : @[]}
            ]
        };
        for (NSString *backend in @[ @"appkit", @"island" ]) {
            [app dispatch:@{
                @"type" : @"settings",
                @"data" : @{
                    @"toast" : @{
                        @"backend" : backend,
                        @"width" : @400,
                        @"margin" : @12,
                        @"bodyMaxLines" : @2,
                        @"profiles" : @[ @{
                            @"radius" : NSNull.null,
                            @"fontSize" : @16,
                            @"light" : @[ NSNull.null, @"#132435", NSNull.null, NSNull.null ]
                        } ],
                        @"islandTriggerWidth" : @240,
                        @"islandTriggerHeight" : @28,
                        @"islandTriggerDelayMs" : @250
                    },
                    @"x" : @1,
                    @"bottom" : @NO,
                    @"follow" : @NO,
                    @"focus" : @"daily",
                    @"theme" : @"system",
                    @"dwell" : @5
                }
            }];
            [app dispatch:@{@"type" : @"notifications", @"items" : @[ card ]}];
            NSPanel *active = (__bridge NSPanel *)app.panel;
            assert(active.visible);
            MDNToastView *toast = (MDNToastView *)active.contentView;
            assert(toast.message.font.pointSize == (app.island ? 13 : 16));
            assert(!toast.hovered && toast.controls.count == 1 && !toast.controls[0].hidden);
            NSRect button = toast.controls[0].frame;
            assert([toast hitTest:NSMakePoint(NSMidX(button), NSMidY(button))] == toast.controls[0]);
            int beforeClick = actionCount;
            [toast.controls[0] performClick:nil];
            assert(actionCount == beforeClick + 1);
            [app press:MDNEnter];
            assert([last[@"type"] isEqual:@"pause"] && [last[@"active"] boolValue]);
            assert(!recentRequests && NSEqualRects(button, toast.controls[0].frame));
            [app press:MDNLeave];
            assert([last[@"type"] isEqual:@"pause"] && ![last[@"active"] boolValue]);
            [app press:app.island ? MDNWake : MDNEnter];
            [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
            assert(!recentRequests && !toast.recent.count && toast.controls.count == 1);
            [app press:MDNMore];
            assert(toast.controls[0].tag == 7);
            [app press:MDNMore];
            assert(toast.controls[0].tag == 30);
            [app press:30];
            NSMutableDictionary *hidden = [card mutableCopy];
            hidden[@"hidden"] = @YES;
            [app dispatch:@{@"type" : @"notifications", @"items" : @[ hidden ]}];
            assert(!toast.controls.count && toast.history.hidden && toast.more.hidden && toast.expand.hidden);
            [app press:MDNClose];
            assert([last[@"type"] isEqual:@"close"] && [last[@"id"] isEqual:@"one"]);
            [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        }
        [app press:MDNWake];
        assert(recentRequests == 1);
        [app dispatch:@{@"type" : @"recent", @"items" : @[]}];
        assert(!app.latest && !app.hover);
        [app press:MDNWake];
        [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
        MDNToastView *idle = (MDNToastView *)((__bridge NSPanel *)app.panel).contentView;
        assert(idle.latest && idle.recent.count == 1 && !idle.controls.count);
        [idle.close performClick:nil];
        assert(!idle.window.visible && !app.latest && !app.hover && !app.recent);
        assert([last[@"type"] isEqual:@"pause"] && ![last[@"active"] boolValue]);
        [app press:MDNWake];
        [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
        // A tall trigger can overlap the close button. Moving there must not reopen the list.
        mdn_panel_watch(app.panel, false, 600, 80, 0);
        NSRect frame = idle.close.frame;
        NSPoint center = NSMakePoint(NSMidX(frame), NSMidY(frame));
        assert([idle hitTest:center] == idle.close);
        NSPoint point = [idle.window convertPointToScreen:center];
        [idle checkTrigger:point];
        [idle.close performClick:nil];
        assert(!idle.window.visible);
        [idle checkTrigger:point];
        assert(recentRequests == 3);
        [idle checkTrigger:NSZeroPoint];
        [idle checkTrigger:point];
        assert(recentRequests == 4);
        [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
        [app dispatch:@{@"type" : @"notifications", @"items" : @[ card ]}];
        assert(!idle.latest && !idle.recent.count && idle.controls.count == 1);
        [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        [app showHistory:2];
        [app dispatch:@{@"type" : @"history", @"items" : @[ card ], @"undo" : @YES}];
        assert(app.table.numberOfRows == 1 && [app.detail.string containsString:@"检查通过"]);
        [app.actions.arrangedSubviews.firstObject performClick:nil];
        assert([last[@"type"] isEqual:@"action"] && [last[@"revision"] isEqual:@"current"]);
        NSButton *operation = [NSButton new];
        for (NSNumber *tag in @[ @0, @1, @2, @3, @9 ]) {
            operation.tag = tag.integerValue;
            [app operation:operation];
            NSString *key = operation.tag < 2 ? @"read" : operation.tag < 4 ? @"pinned" : @"enabled";
            assert(last[key] && [last[key] boolValue] == (tag.integerValue != 1 && tag.integerValue != 3));
        }
        app.search.stringValue = @"找不到";
        [app reload];
        assert(app.table.numberOfRows == 0 && !app.detail.string.length);
        [app.historyWindow close];
        assert([last[@"type"] isEqual:@"history"] && ![last[@"visible"] boolValue]);
        [app showSettings];
        assert(app.metrics[0].integerValue == 16 && !app.metrics[1].stringValue.length);
        assert(app.sidebar.numberOfRows == 6 && app.sidebar.selectedRow == 0);
        assert(!app.login.hiddenOrHasHiddenAncestor && app.width.hiddenOrHasHiddenAncestor);
        app.login.state = NSControlStateValueOn;
        [app.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:1] byExtendingSelection:NO];
        assert(!app.sound.hiddenOrHasHiddenAncestor && app.login.hiddenOrHasHiddenAncestor);
        assert(app.start.superview == app.end.superview);
        [app.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:3] byExtendingSelection:NO];
        assert(!app.useIsland.hiddenOrHasHiddenAncestor && app.width.hiddenOrHasHiddenAncestor);
        [app.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:1] byExtendingSelection:NO];
        app.settingsSearch.stringValue = @"圆角";
        [app controlTextDidChange:[NSNotification notificationWithName:NSControlTextDidChangeNotification
                                                                object:app.settingsSearch]];
        assert(!app.metrics[1].superview.hidden && app.width.superview.hidden);
        assert(!app.islandRadius.hiddenOrHasHiddenAncestor && app.islandRadius.integerValue == 32);
        [app dispatch:@{@"type" : @"notifications", @"items" : @[ card ]}];
        CALayer *originalMask = idle.layer.mask;
        app.islandRadius.integerValue = 0;
        [app changeIslandRadius];
        assert(idle.islandRadius == 0 && idle.layer.mask != originalMask);
        [app loadSettings];
        assert(idle.islandRadius == 32);
        [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        mdn_panel_hide(app.panel, true);
        NSDictionary *before = last;
        app.islandRadius.integerValue = 14;
        [app changeIslandRadius];
        assert(idle.islandRadius == 14 && !idle.window.visible && last == before);
        assert([app.radiusValue.stringValue isEqual:@"14 pt"]);
        app.login.state = NSControlStateValueOn;
        app.settingsSearch.stringValue = @"no match";
        [app filterSettings];
        assert(!app.empty.hidden && [app.pageTitle.stringValue isEqual:@"搜索结果（0）"]);
        app.settingsSearch.stringValue = @"";
        [app filterSettings];
        assert(app.sidebar.selectedRow == 1 && app.login.state == NSControlStateValueOn);
        [app.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:4] byExtendingSelection:NO];
        assert(!app.theme.hiddenOrHasHiddenAncestor && app.theme.selectedSegment == 0);
        app.metrics[1].integerValue = 25;
        app.metrics[2].integerValue = 21;
        app.metrics[3].integerValue = 80;
        app.wells[7].color = [NSColor colorWithSRGBRed:1 green:0 blue:0 alpha:1];
        [app changeProfileColor:app.wells[7]];
        app.theme.selectedSegment = 2;
        [app.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:5] byExtendingSelection:NO];
        assert(!app.sample.hiddenOrHasHiddenAncestor);
        [app.sample selectItemAtIndex:2];
        [app test];
        assert([last[@"type"] isEqual:@"test"] && [last[@"kind"] isEqual:@"progress"]);
        [app save];
        assert([last[@"islandRadius"] integerValue] == 14);
        assert([last[@"login"] boolValue] && [last[@"theme"] isEqual:@"dark"]);
        assert([last[@"profile"][@"fontSize"] integerValue] == 16 && [last[@"profile"][@"radius"] integerValue] == 25);
        assert([last[@"profile"][@"padding"] integerValue] == 21 && [last[@"profile"][@"opacity"] integerValue] == 80);
        assert([last[@"profile"][@"dark"][3] isEqual:@"#FF0000"]);
        assert([last[@"profile"][@"light"][1] isEqual:@"#132435"]);
        [app resetProfile];
        assert(!app.metrics[0].stringValue.length && !app.draft.count);
        [app loadSettings];
        assert(app.metrics[0].integerValue == 16);
        app.width.stringValue = @"abc";
        NSDictionary *saved = last;
        [app save];
        assert(last == saved && app.settingsWindow.attachedSheet);
        assert(app.sidebar.selectedRow == 2 && !app.width.hiddenOrHasHiddenAncestor);
        [app.settingsWindow endSheet:app.settingsWindow.attachedSheet];
        [app.settingsWindow close];
        assert([last[@"type"] isEqual:@"configure"] && [last[@"island"] boolValue]);
        mdn_panel_destroy(app.panel);
    }
}
