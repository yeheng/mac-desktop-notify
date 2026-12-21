// Compile with AppKit, QuartzCore, UserNotifications and ServiceManagement.
#import "../native/macos/App.m"
#include <assert.h>

static NSDictionary *last;
static void receive(const void *context, const uint8_t *bytes, size_t len) {
    last = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:len]
                                           options:0
                                             error:NULL];
    // boolValue also accepts 0/1, but serde expects actual JSON booleans.
    for (NSString *key in @[ @"active", @"visible", @"stack", @"unread", @"read", @"pinned", @"enabled",
                            @"island", @"follow", @"login", @"sound", @"redact", @"quiet.enabled" ]) {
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
            [app press:MDNEnter];
            assert([last[@"type"] isEqual:@"pause"] && [last[@"active"] boolValue]);
            [app press:MDNLeave];
            assert([last[@"type"] isEqual:@"pause"] && ![last[@"active"] boolValue]);
            [app press:MDNEnter];
            [app press:30];
            [app press:MDNClose];
            assert([last[@"type"] isEqual:@"close"] && [last[@"id"] isEqual:@"one"]);
            [app dispatch:@{@"type" : @"notifications", @"items" : @[]}];
        }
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
        app.settingsSearch.stringValue = @"圆角";
        [app controlTextDidChange:[NSNotification notificationWithName:NSControlTextDidChangeNotification
                                                                object:app.settingsSearch]];
        assert(!app.metrics[1].superview.hidden && app.width.superview.hidden);
        app.settingsSearch.stringValue = @"no match";
        [app filterSettings];
        assert(!app.empty.hidden);
        app.settingsSearch.stringValue = @"";
        [app filterSettings];
        app.metrics[1].integerValue = 25;
        app.metrics[2].integerValue = 21;
        app.metrics[3].integerValue = 80;
        app.wells[7].color = [NSColor colorWithSRGBRed:1 green:0 blue:0 alpha:1];
        [app changeProfileColor:app.wells[7]];
        app.useIsland.state = 0;
        [app.theme selectItemAtIndex:2];
        NSDictionary *before = last;
        [app previewSettings];
        NSPanel *preview = (__bridge NSPanel *)app.previewPanel;
        MDNToastView *view = (MDNToastView *)preview.contentView;
        assert(last == before && preview.visible && app.previewPanel != app.panel);
        assert(view.message.font.pointSize == 16 && view.surface.layer.cornerRadius == 25);
        assert(view.message.frame.origin.x == 21 && fabs(preview.alphaValue - 0.8) < 0.01);
        assert([view.meter.accent isEqual:mdn_color(@"#FF0000")]);
        app.useIsland.state = 1;
        [app save];
        assert(!app.previewPanel && [last[@"profile"][@"dark"][3] isEqual:@"#FF0000"]);
        assert([last[@"profile"][@"light"][1] isEqual:@"#132435"]);
        [app resetProfile];
        assert(!app.metrics[0].stringValue.length && !app.draft.count);
        [app loadSettings];
        assert(app.metrics[0].integerValue == 16);
        app.width.stringValue = @"abc";
        NSDictionary *saved = last;
        [app save];
        assert(last == saved && app.settingsWindow.attachedSheet);
        [app.settingsWindow endSheet:app.settingsWindow.attachedSheet];
        [app.settingsWindow close];
        assert([last[@"type"] isEqual:@"configure"] && [last[@"island"] boolValue]);
        [app showWorkshop];
        assert([last[@"type"] isEqual:@"scripts"]);
        mdn_panel_destroy(app.panel);
    }
}
