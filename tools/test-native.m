// Compile with AppKit, QuartzCore, UserNotifications and ServiceManagement.
#import "../native/macos/App.m"
#import "../native/macos/HistoryCell.m"
#import "../native/macos/Window.m"
#import "../native/macos/HistoryWindow.m"
#import "../native/macos/SettingsWindow.m"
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
        MDNHistoryWindow *inbox = app.inbox;
        MDNSettingsWindow *preferences = app.preferences;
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
            [app press:MDNEnter text:nil];
            assert([last[@"type"] isEqual:@"pause"] && [last[@"active"] boolValue]);
            assert(!recentRequests && NSEqualRects(button, toast.controls[0].frame));
            [app press:MDNLeave text:nil];
            assert([last[@"type"] isEqual:@"pause"] && ![last[@"active"] boolValue]);
            [app press:app.island ? MDNWake : MDNEnter text:nil];
            [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
            assert(!recentRequests && !toast.recent.count && toast.controls.count == 1);
            [app press:MDNMore text:nil];
            assert(toast.controls[0].tag == 7);
            [app press:MDNMore text:nil];
            assert(toast.controls[0].tag == 30);
            [app press:30 text:nil];
            NSMutableDictionary *hidden = [card mutableCopy];
            hidden[@"hidden"] = @YES;
            [app dispatch:@{@"type" : @"notifications", @"items" : @[ hidden ]}];
            assert(!toast.controls.count && toast.history.hidden && toast.more.hidden && toast.expand.hidden);
            [app press:MDNClose text:nil];
            assert([last[@"type"] isEqual:@"close"] && [last[@"id"] isEqual:@"one"]);
            [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        }
        [app press:MDNWake text:nil];
        assert(recentRequests == 1);
        [app dispatch:@{@"type" : @"recent", @"items" : @[]}];
        assert(!app.latest && !app.hover);
        [app press:MDNWake text:nil];
        [app dispatch:@{@"type" : @"recent", @"items" : @[ card ]}];
        MDNToastView *idle = (MDNToastView *)((__bridge NSPanel *)app.panel).contentView;
        assert(idle.latest && idle.recent.count == 1 && !idle.controls.count);
        [idle.close performClick:nil];
        assert(!idle.window.visible && !app.latest && !app.hover && !app.recent);
        assert([last[@"type"] isEqual:@"pause"] && ![last[@"active"] boolValue]);
        [app press:MDNWake text:nil];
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
        [inbox showHistory:2];
        [app dispatch:@{@"type" : @"history", @"items" : @[ card ], @"undo" : @YES}];
        assert(inbox.table.numberOfRows == 1 && [inbox.detail.string containsString:@"检查通过"]);
        NSButton *oldAction = inbox.actions.subviews.firstObject;
        [oldAction performClick:nil];
        assert([last[@"type"] isEqual:@"action"] && [last[@"revision"] isEqual:@"current"]);
        NSButton *operation = [NSButton new];
        for (NSNumber *tag in @[ @0, @1, @2, @3, @9 ]) {
            operation.tag = tag.integerValue;
            [inbox operation:operation];
            NSString *key = operation.tag < 2 ? @"read" : operation.tag < 4 ? @"pinned" : @"enabled";
            assert(last[key] && [last[key] boolValue] == (tag.integerValue != 1 && tag.integerValue != 3));
        }
        inbox.search.stringValue = @"找不到";
        [inbox reload];
        assert(inbox.table.numberOfRows == 0 && !inbox.detail.string.length);
        assert([inbox.placeholder.stringValue containsString:@"没有找到"] && !inbox.resetButton.hidden);
        [inbox emptyAction];
        assert(!inbox.historyFilter && inbox.table.numberOfRows == 1);
        NSMutableDictionary *failed = [card mutableCopy];
        [failed addEntriesFromDictionary:@{@"id":@"two", @"state":@"failed", @"status":@"失败", @"retry":@YES}];
        NSMutableDictionary *done = [card mutableCopy];
        [done addEntriesFromDictionary:@{@"id":@"three", @"state":@"succeeded", @"status":@"成功", @"read":@YES}];
        NSMutableDictionary *active = [card mutableCopy];
        [active addEntriesFromDictionary:@{@"progress":@0.72, @"status":@"进行中", @"blocks":@[@{@"text":@"检查通过"}]}];
        [app dispatch:@{@"type":@"history", @"items":@[active, failed, done], @"undo":@NO}];
        assert(!inbox.taskProgress.hidden && inbox.taskProgress.doubleValue == 0.72);
        assert(![inbox.detail.string containsString:@"**"] && [inbox.detail.string containsString:@"72%"]);
        [inbox.table selectRowIndexes:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(0, 2)] byExtendingSelection:NO];
        assert(inbox.tools.hidden && !inbox.actions.subviews.count && !inbox.detail.string.length);
        assert([inbox.placeholder.stringValue containsString:@"2 条"]);
        NSDictionary *beforeClick = last;
        [inbox historyAction:oldAction];
        assert(last == beforeClick);
        [inbox operation:inbox.readButton];
        assert([last[@"ids"] count] == 2 && [last[@"read"] boolValue]);
        for (NSInteger filter = 4; filter <= 6; filter++) {
            [inbox selectFilterTag:filter];
            [inbox filterChanged:inbox.filter];
            assert(inbox.rows.count == 1 && inbox.historyFilter == filter);
            assert([inbox.rows.firstObject[@"id"] isEqual:filter == 5 ? @"three" : @"two"]);
        }
        inbox.scope.selectedSegment = 1;
        [inbox filterChanged:inbox.scope];
        assert(!inbox.rows.count && [inbox.placeholder.stringValue containsString:@"待处理"]);
        [inbox resetHistory];
        [app dispatch:@{@"type":@"history", @"items":@[], @"undo":@YES}];
        [inbox emptyAction];
        assert([last[@"type"] isEqual:@"test"] && inbox.undoButton.enabled);
        [inbox.window close];
        assert([last[@"type"] isEqual:@"history"] && ![last[@"visible"] boolValue]);
        [app dispatch:@{@"type":@"history", @"items":@[card], @"undo":@NO}];
        assert(!inbox.history.count && !inbox.rows.count);
        [preferences showSettings];
        assert(preferences.metrics[0].integerValue == 16 && !preferences.metrics[1].stringValue.length);
        assert(preferences.sidebar.numberOfRows == 6 && preferences.sidebar.selectedRow == 0);
        assert(!preferences.login.hiddenOrHasHiddenAncestor && preferences.width.hiddenOrHasHiddenAncestor);
        preferences.login.state = NSControlStateValueOn;
        [preferences.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:1] byExtendingSelection:NO];
        assert(!preferences.sound.hiddenOrHasHiddenAncestor && preferences.login.hiddenOrHasHiddenAncestor);
        assert(preferences.start.superview == preferences.end.superview);
        [preferences.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:3] byExtendingSelection:NO];
        assert(!preferences.displayMode.hiddenOrHasHiddenAncestor && preferences.width.hiddenOrHasHiddenAncestor);
        [preferences.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:1] byExtendingSelection:NO];
        preferences.settingsSearch.stringValue = @"圆角";
        [preferences controlTextDidChange:[NSNotification notificationWithName:NSControlTextDidChangeNotification
                                                                object:preferences.settingsSearch]];
        assert(!preferences.metrics[1].superview.hidden && preferences.width.superview.hidden);
        assert(!preferences.islandRadius.hiddenOrHasHiddenAncestor && preferences.islandRadius.integerValue == 32);
        [app dispatch:@{@"type" : @"notifications", @"items" : @[ card ]}];
        CALayer *originalMask = idle.layer.mask;
        preferences.islandRadius.integerValue = 0;
        [preferences changeIslandRadius];
        assert(idle.islandRadius == 0 && idle.layer.mask != originalMask);
        [preferences loadSettings];
        assert(idle.islandRadius == 32);
        [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        mdn_panel_hide(app.panel, true);
        NSDictionary *before = last;
        preferences.islandRadius.integerValue = 14;
        [preferences changeIslandRadius];
        assert(idle.islandRadius == 14 && !idle.window.visible && last == before);
        assert([preferences.radiusValue.stringValue isEqual:@"14 pt"]);
        preferences.login.state = NSControlStateValueOn;
        preferences.settingsSearch.stringValue = @"no match";
        [preferences filterSettings];
        assert(!preferences.empty.hidden && [preferences.pageTitle.stringValue isEqual:@"搜索结果（0）"]);
        preferences.settingsSearch.stringValue = @"";
        [preferences filterSettings];
        assert(preferences.sidebar.selectedRow == 1 && preferences.login.state == NSControlStateValueOn);
        [preferences.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:4] byExtendingSelection:NO];
        assert(!preferences.theme.hiddenOrHasHiddenAncestor && preferences.theme.selectedSegment == 0);
        preferences.metrics[1].integerValue = 25;
        preferences.metrics[2].integerValue = 21;
        preferences.metrics[3].integerValue = 80;
        preferences.wells[7].color = [NSColor colorWithSRGBRed:1 green:0 blue:0 alpha:1];
        [preferences changeProfileColor:preferences.wells[7]];
        preferences.theme.selectedSegment = 2;
        [preferences.sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:5] byExtendingSelection:NO];
        assert(!preferences.sample.hiddenOrHasHiddenAncestor);
        [preferences.sample selectItemAtIndex:2];
        [preferences test];
        assert([last[@"type"] isEqual:@"test"] && [last[@"kind"] isEqual:@"progress"]);
        [preferences save];
        assert([last[@"islandRadius"] integerValue] == 14);
        assert([last[@"login"] boolValue] && [last[@"theme"] isEqual:@"dark"]);
        assert([last[@"profile"][@"fontSize"] integerValue] == 16 && [last[@"profile"][@"radius"] integerValue] == 25);
        assert([last[@"profile"][@"padding"] integerValue] == 21 && [last[@"profile"][@"opacity"] integerValue] == 80);
        assert([last[@"profile"][@"dark"][3] isEqual:@"#FF0000"]);
        assert([last[@"profile"][@"light"][1] isEqual:@"#132435"]);
        [preferences resetProfile];
        assert(!preferences.metrics[0].stringValue.length && !preferences.draft.count);
        [preferences loadSettings];
        assert(preferences.metrics[0].integerValue == 16);
        preferences.width.stringValue = @"abc";
        NSDictionary *saved = last;
        [preferences save];
        assert(last == saved && !preferences.window.attachedSheet);
        assert(preferences.sidebar.selectedRow == 2 && !preferences.width.hiddenOrHasHiddenAncestor);
        assert([preferences.statusLabel.stringValue containsString:@"请检查宽度"]);
        preferences.allowClose = YES;
        [preferences.window close];
        assert(!preferences.window.visible && last == saved);
        assert([saved[@"type"] isEqual:@"configure"] && [saved[@"island"] boolValue]);
        mdn_panel_destroy(app.panel);
    }
}
