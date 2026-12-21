// Compile with AppKit, QuartzCore, UserNotifications and ServiceManagement.
#import "../native/macos/App.m"
#include <assert.h>

static NSDictionary *last;
static void receive(const void *context, const uint8_t *bytes, size_t len) {
    last = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:len]
                                           options:0
                                             error:NULL];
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
                    @"toast" : @{@"backend" : backend, @"width" : @400, @"margin" : @12, @"bodyMaxLines" : @2},
                    @"x" : @1,
                    @"bottom" : @NO,
                    @"follow" : @NO,
                    @"focus" : @"daily",
                    @"theme" : @"system",
                    @"dwell" : @5
                }
            }];
            [app dispatch:@{@"type" : @"notifications", @"items" : @[ card ]}];
            assert([(__bridge NSPanel *)app.panel isVisible]);
            [app press:MDNEnter];
            assert([last[@"type"] isEqual:@"pause"] && [last[@"active"] boolValue]);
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
        app.search.stringValue = @"找不到";
        [app reload];
        assert(app.table.numberOfRows == 0 && !app.detail.string.length);
        [app.historyWindow close];
        assert([last[@"type"] isEqual:@"history"] && ![last[@"visible"] boolValue]);
        [app showSettings];
        [app save];
        assert([last[@"type"] isEqual:@"configure"] && [last[@"island"] boolValue]);
        [app showWorkshop];
        assert([last[@"type"] isEqual:@"scripts"]);
        mdn_panel_destroy(app.panel);
    }
}
