// clang -fobjc-arc -framework AppKit -framework QuartzCore tools/test-appkit-toast.m -o /tmp/mdn-panel-test
#import "../src/appkit_toast.m"
#include <assert.h>

static int received, wakes;
static void waitFor(double seconds) {
    [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:seconds]];
}
static void event(const void *context, int action, const void *bytes, size_t len) {
    assert(context == &received);
    received = action;
    if (action == MDNWake) wakes++;
}

static void show(void *panel, NSDictionary *payload) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    mdn_panel_show(panel, data.bytes, data.length);
}

static void checkActions(void *handle, NSDictionary *base, NSEvent *mouse) {
    NSPanel *panel = (__bridge NSPanel *)handle;
    MDNToastView *view = (MDNToastView *)panel.contentView;
    NSMutableDictionary *data = [base mutableCopy];
    [data removeObjectForKey:@"compactAfter"];
    data[@"enter"] = @NO;
    data[@"buttons"] = @[@[@30, @"允许…", @"primary"], @[@31, @"驳回…", @"danger"]];
    NSAppearance *original = panel.appearance;
    for (NSString *mode in @[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) {
        panel.appearance = [NSAppearance appearanceNamed:mode];
        show(handle, data);
        MDNActionButton *allow = (MDNActionButton *)view.controls[0];
        MDNActionButton *reject = (MDNActionButton *)view.controls[1];
        assert(allow.primary && reject.danger && !reject.primary);
        assert(NSMinX(reject.frame) - NSMaxX(allow.frame) >= 8);
        for (MDNActionButton *button in @[allow, reject]) {
            NSRect frame = button.frame;
            assert(button.layer.cornerRadius == NSHeight(frame) / 2 && button.layer.borderWidth == 0);
            NSColor *idle = [NSColor colorWithCGColor:button.layer.backgroundColor];
            for (int hover = 0; hover <= 1; hover++) {
                if (hover) [button mouseEntered:mouse];
                NSColor *bg = [NSColor colorWithCGColor:button.layer.backgroundColor];
                NSColor *fg = [button.attributedTitle attribute:NSForegroundColorAttributeName atIndex:0 effectiveRange:NULL];
                CGFloat a = mdn_luminance(bg), b = mdn_luminance(fg);
                assert(fg && (MAX(a,b)+0.05)/(MIN(a,b)+0.05) >= 4.5);
                assert(NSEqualRects(frame, button.frame));
                if (hover) assert(![idle isEqual:bg]);
            }
            [button mouseExited:mouse];
            assert([idle isEqual:[NSColor colorWithCGColor:button.layer.backgroundColor]]);
            [button performClick:nil];
            assert(received == button.tag);
        }
    }
    data[@"buttons"] = @[@[@30, @"详情", @"default"]];
    show(handle, data);
    MDNActionButton *plain = (MDNActionButton *)view.controls.firstObject;
    assert(!plain.primary && !plain.danger && NSWidth(plain.frame) < NSWidth(view.message.frame));
    data[@"buttons"] = @[@[@30, @"一个需要单独占一行的长操作名称", @"primary"], @[@31, @"跳过", @"primary"]];
    show(handle, data);
    assert(![(MDNActionButton *)view.controls[1] primary]);
    assert(NSMinY(view.controls[0].frame) > NSMaxY(view.controls[1].frame));
    panel.appearance = original;
    show(handle, base);
}

int main(int argc, const char **argv) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        void *handle = mdn_panel_create(event, &received, false);
        NSPanel *panel = (__bridge NSPanel *)handle;
        MDNToastView *view = (MDNToastView *)panel.contentView;
        NSMutableDictionary *data = [@{
            @"width":@356, @"margin":@16, @"topGap":@16, @"prominent":@YES, @"x":@1, @"bottom":@NO, @"lines":@2,
            @"title":@"正在构建", @"detail":@"CI · 运行中",
            @"body":@"正在整理构建产物并验证应用签名。", @"expand":@"展开 3",
            @"reduce":@YES, @"taskProgress":@YES, @"percent":@"65%", @"close":@YES, @"more":@YES
        } mutableCopy];
        show(handle, data);
        mdn_panel_progress(handle, 0.65, 0);
        [panel displayIfNeeded];
        assert(panel.visible && !panel.keyWindow);
        assert(NSWidth(panel.frame) == 356 && NSHeight(view.message.frame) > 0);
        assert(fabs(NSWidth(view.meter.fill.bounds) - NSWidth(view.meter.frame) * 0.65) < 0.01);
        assert(!view.expand.hidden);
        assert(NSMinX(view.titleLabel.frame) == 16 && NSMinX(view.message.frame) == 16);
        assert(view.close.image && !view.more.image);
        for (NSView *child in view.surface.subviews)
            assert(![child isKindOfClass:NSImageView.class]);
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
        if (@available(macOS 26.0, *)) {
            assert([view.subviews.firstObject isKindOfClass:NSGlassEffectView.class]);
        }
#endif
        NSEvent *mouse = [NSEvent enterExitEventWithType:NSEventTypeMouseEntered location:NSZeroPoint
            modifierFlags:0 timestamp:0 windowNumber:panel.windowNumber context:nil
            eventNumber:1 trackingNumber:0 userData:NULL];
        [view mouseEntered:mouse]; assert(received == MDNEnter);
        for (NSButton *b in @[view.expand,view.more,view.close]) {
            assert([view hitTest:NSMakePoint(NSMidX(b.frame), NSMidY(b.frame))] == b);
        }
        assert(view.meter.isAccessibilityElement && !view.percent.hidden);
        assert([view hitTest:NSMakePoint(140, 43)] == view.open);
        [view mouseExited:mouse]; assert(received == MDNLeave);
        [view.close performClick:nil]; assert(received == MDNClose);
        [view.expand performClick:nil]; assert(received == MDNExpand);
        [view.open performClick:nil]; assert(received == MDNOpen);
        if (argc == 2) {
            NSBitmapImageRep *image = [view bitmapImageRepForCachingDisplayInRect:view.bounds];
            [view cacheDisplayInRect:view.bounds toBitmapImageRep:image];
            assert([[image representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
                writeToFile:[NSString stringWithUTF8String:argv[1]] atomically:YES]);
        }
        checkActions(handle, data, mouse);
        data[@"body"] = @"第一行\n第二行\n第三行";
        CGFloat anchor = NSMaxY(panel.frame);
        data[@"buttons"] = @[@[@105,@"5 分钟后提醒"], @[@115,@"15 分钟后提醒"], @[@160,@"1 小时后提醒"],
            @[@7,@"收起并保留未读"], @[@8,@"本组静音 1 小时"]];
        for (NSNumber *width in @[@356, @260, @160]) {
            data[@"width"] = width;
            show(handle, data);
            assert(NSMaxY(panel.frame) == anchor);
            assert(view.controls.count == 5);
            assert(NSMaxY(view.detail.frame) <= NSMinY(view.message.frame));
            for (NSButton *b in @[view.more,view.close,view.expand]) {
                assert(NSContainsRect(view.open.frame, b.frame));
                assert(!NSIntersectsRect(b.frame, view.detail.frame));
                assert(!NSIntersectsRect(b.frame, view.titleLabel.frame));
            }
            for (NSButton *b in view.controls) {
                assert(NSContainsRect(view.bounds, b.frame) && !NSIntersectsRect(b.frame, view.open.frame));
                assert([view hitTest:NSMakePoint(NSMidX(b.frame),NSMidY(b.frame))] == b);
            }
        }
        [view.controls.firstObject performClick:nil]; assert(received == 105);
        data[@"width"] = @356;
        data[@"buttons"] = @[];
        data[@"more"] = data[@"close"] = data[@"taskProgress"] = @NO;
        [data removeObjectForKey:@"percent"];
        CGFloat top = NSMaxY(panel.frame);
        show(handle, data);
        assert(view.close.hidden && view.more.hidden && NSMaxY(panel.frame) == top);
        assert(!view.controls.count && view.percent.hidden && !view.meter.isAccessibilityElement);
        mdn_panel_progress(handle, 0.8, 4);
        assert([view.meter.fill animationForKey:@"countdown"].duration == 4);
        mdn_panel_progress(handle, 0.6, 0);
        assert(![view.meter.fill animationForKey:@"countdown"]);
        assert(fabs(NSWidth(view.meter.fill.bounds) - NSWidth(view.meter.frame) * 0.6) < 0.01);
        assert(NSHeight(view.message.frame) > 18 && NSHeight(view.message.frame) <= 36);
        data[@"detail"] = @"";
        data[@"expand"] = @"";
        data[@"body"] = @"已完成";
        data[@"width"] = @343;
        data[@"margin"] = @17;
        data[@"topGap"] = @10;
        data[@"prominent"] = @NO;
        data[@"close"] = data[@"more"] = @YES;
        show(handle, data);
        assert(NSWidth(panel.frame) == 343);
        CGFloat shortHeight = NSHeight(panel.frame);
        CGFloat titleY = NSMinY(panel.frame) + NSMinY(view.titleLabel.frame);
        assert(shortHeight >= 62 && shortHeight <= 98);
        assert(NSMaxY(panel.frame) == NSMaxY(view.target.visibleFrame) - 10);
        assert(NSMaxX(panel.frame) == NSMaxX(view.target.visibleFrame) - 17);
        assert(NSEqualRects(view.surface.bounds, view.bounds));
        assert(view.travel == 360);
        if (!NSWorkspace.sharedWorkspace.voiceOverEnabled)
            assert(view.close.hidden && view.more.hidden && view.expand.hidden);
        [view mouseEntered:mouse];
        assert(!view.close.hidden && !view.more.hidden && view.expand.hidden);
        assert(NSMinY(panel.frame) + NSMinY(view.titleLabel.frame) == titleY);
        assert(NSMaxY(view.close.frame) < NSMinY(view.message.frame));
        assert(NSMaxX(view.more.frame) < NSMinX(view.close.frame));
        [view mouseExited:mouse];
        data[@"body"] = @"已生成测试包 🎉";
        data[@"detail"] = @"BuildKit";
        show(handle, data);
        assert(NSHeight(panel.frame) >= shortHeight && !view.detail.hidden);
        assert([view.message.stringValue hasSuffix:@"🎉"]);
        assert(NSMinX(view.titleLabel.frame) == NSMinX(view.detail.frame));
        assert(NSMaxY(view.detail.frame) < NSMinY(view.message.frame));
        data[@"title"] = @"这是一条内容很长的标题，应该优先展示标题而不是挤入来源";
        show(handle, data);
        assert(!view.detail.hidden);
        assert(NSWidth(view.titleLabel.frame) == NSWidth(view.message.frame));
        assert(NSHeight(view.titleLabel.frame) > 20 && NSHeight(view.titleLabel.frame) <= 40);
        assert(NSMaxY(view.message.frame) < NSMinY(view.titleLabel.frame));
        data[@"margin"] = @16;
        data[@"x"] = @0;
        data[@"bottom"] = @YES;
        data[@"reduce"] = @NO;
        show(handle, data);
        assert(NSMinX(panel.frame) == round(NSMinX(view.target.visibleFrame) + 16));
        assert(NSMinY(panel.frame) == round(NSMinY(view.target.visibleFrame) + 16));
        mdn_panel_hide(handle, false);
        if (!NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion)
            assert([view.layer animationForKey:@"dismiss"].duration == 0.167);
        data[@"enter"] = @YES;
        data[@"reduce"] = @NO;
        show(handle, data);
        assert([view.layer animationForKey:@"slide"].duration == 0.42 && !panel.ignoresMouseEvents);
        assert(![view.layer animationForKey:@"dismiss"]);
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.24]];
        assert(panel.visible);
        data[@"hidden"] = @YES;
        show(handle, data);
        assert(![view.layer animationForKey:@"slide"]);
        mdn_panel_hide(handle, true);
        assert(!panel.visible && !view.message.stringValue.length);
        mdn_panel_destroy(handle);
        assert(!view.callback);
        handle = mdn_panel_create(event, &received, true);
        panel = (__bridge NSPanel *)handle;
        view = (MDNToastView *)panel.contentView;
        NSRect screenFrame = NSScreen.screens.firstObject.frame;
        NSPoint trigger = NSMakePoint(NSMidX(screenFrame), NSMaxY(screenFrame) - 4);
        NSPoint outside = NSMakePoint(trigger.x + 51, trigger.y);
        mdn_panel_watch(handle, false, 100, 10, 80);
        [view checkTrigger:outside];
        [view checkTrigger:NSMakePoint(trigger.x, trigger.y - 8)];
        assert(!view.wakeTimer);
        for (int i = 0; i < 8; i++) {
            [view checkTrigger:trigger];
            assert(view.wakeTimer.valid);
            [view checkTrigger:outside];
        }
        waitFor(0.12);
        assert(!wakes);
        [view checkTrigger:trigger];
        NSTimer *pending = view.wakeTimer;
        [view checkTrigger:NSMakePoint(trigger.x + 45, trigger.y)];
        assert(view.wakeTimer == pending);
        waitFor(0.12);
        assert(received == MDNWake && wakes == 1);
        [view checkTrigger:trigger];
        waitFor(0.12);
        assert(wakes == 1);
        [view checkTrigger:outside];
        [view checkTrigger:trigger];
        mdn_panel_watch(handle, false, 240, 28, 0);
        assert(!view.wakeTimer && !view.overTrigger);
        [view checkTrigger:outside];
        assert(wakes == 2);
        [view checkTrigger:NSMakePoint(NSMinX(screenFrame), trigger.y)];
        mdn_panel_watch(handle, false, 240, 28, 80);
        data[@"bottom"] = data[@"hidden"] = @NO;
        data[@"x"] = @0.5;
        data[@"title"] = @"正在打包";
        data[@"compactAfter"] = @0.55;
        data[@"width"] = @448;
        data[@"source"] = @"BuildKit";
        data[@"percent"] = @"65%";
        data[@"taskProgress"] = @YES;
        data[@"enter"] = @YES;
        show(handle, data);
        mdn_panel_progress(handle, 0.65, 0);
        CGFloat edge = NSMaxY(panel.frame);
        assert(edge == NSMaxY(view.target.frame));
        assert(fabs(NSMidX(panel.frame) - NSMidX(view.target.frame)) <= 0.5);
        assert(view.island && [view.layer.mask animationForKey:@"shape"]);
        assert(NSWidth(panel.frame) == 448 && !view.message.hidden);
        assert(NSMaxX(view.source.frame) < (NSWidth(panel.frame) - view.notchWidth) / 2);
        assert(NSMinX(view.percent.frame) > (NSWidth(panel.frame) + view.notchWidth) / 2);
        assert(NSMaxY(view.titleLabel.frame) <= NSHeight(panel.frame) - view.barHeight);
        data[@"enter"] = @NO;
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.44]];
        show(handle, data);
        mdn_panel_progress(handle, 0.65, 0);
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.48]];
        if (!NSWorkspace.sharedWorkspace.voiceOverEnabled && !view.hovered) {
            assert(view.compact && view.message.hidden && NSHeight(panel.frame) == view.barHeight);
            assert(NSWidth(panel.frame) < 448 && NSMaxY(panel.frame) == edge);
            assert(fabs(NSWidth(view.meter.fill.bounds) - NSWidth(view.meter.frame) * 0.65) < 0.01);
            assert(NSMaxX(view.titleLabel.frame) < (NSWidth(panel.frame) - view.notchWidth) / 2);
            received = 0;
            [view mouseEntered:mouse];
            [view mouseExited:mouse];
            waitFor(0.12);
            assert(view.compact && received == 0);
            [view mouseEntered:mouse];
            assert(view.compact);
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.18]];
            assert(!view.compact && !view.message.hidden && !view.more.hidden);
            assert(NSWidth(panel.frame) == 448 && NSMaxY(panel.frame) == edge);
            [view mouseExited:mouse];
        }
        [data removeObjectForKey:@"compactAfter"];
        checkActions(handle, data, mouse);
        data[@"page"] = @YES;
        data[@"latest"] = data[@"manage"] = @YES;
        data[@"buttons"] = @[];
        data[@"recent"] = @[@{@"title":@"第一条", @"body":@"最近的摘要", @"status":@"待处理"},
                            @{@"title":@"第二条", @"body":@"上一条摘要"}];
        mdn_panel_hide(handle, false);
        show(handle, data);
        assert(NSMaxY(panel.frame) == edge && NSMinY(view.recent[0].frame) >= NSMaxY(view.recent[1].frame));
        assert(![view.surface.layer animationForKey:@"ink"]);
        MDNHistoryRow *first = (MDNHistoryRow *)view.recent[0];
        MDNHistoryRow *second = (MDNHistoryRow *)view.recent[1];
        assert(!first.summary.hidden && !second.summary.hidden);
        assert([first.summary.stringValue isEqualToString:@"待处理 · 最近的摘要"]);
        assert([second.summary.stringValue isEqualToString:@"上一条摘要"]);
        NSRect stable = second.frame;
        [first mouseEntered:mouse];
        assert(NSEqualRects(second.frame, stable) && !first.summary.hidden);
        [first mouseExited:mouse];
        assert(!first.summary.hidden);
        assert(!view.manage.hidden && NSMaxY(view.manage.frame) <= NSMinY(second.frame));
        [view.manage performClick:nil]; assert(received == MDNManage);
        [second performClick:nil]; assert(received == 1001);
        [data removeObjectsForKeys:@[@"recent", @"latest"]];
        data[@"front"] = data[@"history"] = data[@"close"] = @YES;
        data[@"prominent"] = @NO;
        data[@"expand"] = @"";
        data[@"buttons"] = @[];
        data[@"body"] = @"第一行\n第二行\n第三行\n第四行\n第五行";
        data[@"lines"] = @2;
        show(handle, data);
        assert(view.longBody && view.expand.hidden);
        [view mouseEntered:mouse];
        assert(!view.history.hidden && !view.close.hidden);
        for (NSButton *tool in @[view.close, view.history]) {
            assert(!NSIntersectsRect(tool.frame, view.titleLabel.frame));
            assert(NSMidY(tool.frame) > NSMaxY(view.message.frame));
            assert([view hitTest:NSMakePoint(NSMidX(tool.frame), NSMidY(tool.frame))] == tool);
        }
        received = 0;
        [view mouseExited:mouse];
        [view mouseEntered:mouse];
        waitFor(0.23);
        assert(view.hovered && received == 0);
        [view mouseExited:mouse];
        waitFor(0.23);
        assert(received == MDNLeave && view.history.hidden && view.close.hidden);
        [view mouseEntered:mouse];
        data[@"form"] = data[@"needsChoice"] = @YES;
        data[@"more"] = data[@"taskProgress"] = @NO;
        data[@"title"] = @"部署到哪个环境？";
        data[@"body"] = @"构建 #128 已通过测试，可以发布。";
        data[@"detail"] = @"";
        data[@"percent"] = @"45 秒";
        data[@"expand"] = @"取消";
        data[@"buttons"] = @[@[@40, @"预发"], @[@41, @"生产"], @[@50, @"确认部署"]];
        data[@"latest"] = @NO;
        data[@"recent"] = @[@{@"title":@"前一条"}, @{@"title":@"更早一条"}];
        data[@"comment"] = @"draft";
        show(handle, data);
        assert(!panel.keyWindow && !view.longBody);
        assert(!view.controls.lastObject.enabled && !view.commentLabel.hidden);
        assert(NSMinY(view.controls[0].frame) == NSMinY(view.controls[1].frame));
        assert(NSMinY(view.controls[1].frame) > NSMaxY(view.comment.frame));
        assert(NSMinY(view.comment.frame) > NSMaxY(view.controls[2].frame));
        assert(!NSIntersectsRect(view.expand.frame, view.controls[2].frame));
        assert(!view.recent.count && NSMaxY(view.manage.frame) <= NSMinY(view.controls.lastObject.frame));
        [panel makeKeyWindow];
        [panel makeFirstResponder:view.comment];
        received = 0;
        [view mouseExited:mouse];
        waitFor(0.23);
        assert(received != MDNLeave);
        [view mouseEntered:mouse];
        NSRect original = panel.frame;
        view.comment.stringValue = @"同意";
        data[@"selected"] = @40;
        data[@"needsChoice"] = @NO;
        show(handle, data);
        assert(view.controls.lastObject.enabled && view.controls[0].layer.borderWidth == 1);
        data[@"selected"] = @41;
        show(handle, data);
        assert([view.comment.stringValue isEqualToString:@"同意"]);
        assert(NSEqualRects(original, panel.frame) && view.controls[0].layer.borderWidth == 0);
        assert(view.controls[1].layer.borderWidth == 1);
        [view.controls[2] performClick:nil]; assert(received == MDNConfirm);
        data[@"width"] = @320;
        data[@"buttons"] = @[@[@40, @"这是一个很长的选项标题，应该独占一行"], @[@41, @"生产"], @[@50, @"确认部署"]];
        show(handle, data);
        assert(NSMinY(view.controls[0].frame) > NSMaxY(view.controls[1].frame));
        assert(NSMinY(view.controls[1].frame) > NSMaxY(view.comment.frame));
        NSMutableArray *many = [NSMutableArray array];
        for (int i = 0; i < 24; i++) [many addObject:@[@(200 + i), @"部署到指定的生产环境，需要二次确认"]];
        [many addObject:@[@50, @"确认部署"]];
        data[@"buttons"] = many;
        show(handle, data);
        assert(view.choiceScroll && NSMaxY(view.comment.frame) < NSMinY(view.choiceScroll.frame));
        assert(NSContainsRect(view.bounds, view.controls.lastObject.frame));
        assert(view.controls.firstObject.superview == view.choiceScroll.documentView);
        assert(view.controls.lastObject.superview == view.surface);
        data[@"retainDraft"] = data[@"comment"];
        [data removeObjectsForKeys:@[@"comment", @"buttons"]];
        show(handle, data);
        assert([view.comment.stringValue isEqualToString:@"同意"] && !view.controls.count);
        [data removeObjectsForKeys:@[@"page", @"retainDraft", @"recent", @"manage", @"buttons", @"form", @"selected", @"needsChoice", @"front", @"history"]];
        data[@"hidden"] = @YES;
        data[@"title"] = @"通知（内容已隐藏）";
        data[@"body"] = data[@"detail"] = @"";
        [data removeObjectsForKeys:@[@"compactAfter", @"source", @"percent", @"taskProgress"]];
        show(handle, data);
        assert(!view.comment && !view.choiceScroll && !view.controls.count && ![view.layer.mask animationForKey:@"shape"] && !view.compact && !view.message.stringValue.length && !view.source.stringValue.length);
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.32]];
        assert(!view.compact && ![view.layer.mask animationForKey:@"shape"]);
        data[@"hidden"] = @NO;
        data[@"reduce"] = @YES;
        data[@"enter"] = @YES;
        data[@"compactAfter"] = @0.01;
        show(handle, data);
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.03]];
        assert(![view.layer.mask animationForKey:@"shape"] && ![view.layer animationForKey:@"slide"]);
        mdn_panel_hide(handle, false);
        assert(!panel.visible && !view.settled);
        mdn_panel_watch(handle, false, 600, 28, 0);
        [view checkTrigger:NSMakePoint(trigger.x + 290, trigger.y)];
        assert(wakes == 3);
        data[@"page"] = @YES;
        [data removeObjectForKey:@"compactAfter"];
        show(handle, data);
        assert(view.hovered);
        received = 0;
        [view checkTrigger:NSMakePoint(trigger.x + 310, trigger.y)];
        waitFor(0.23);
        assert(received == MDNLeave);
        mdn_panel_hide(handle, true);
        mdn_panel_watch(handle, false, 240, 28, 80);
        [view checkTrigger:trigger];
        assert(view.wakeTimer.valid);
        mdn_panel_destroy(handle);
        waitFor(0.12);
        assert(wakes == 3);

        handle = mdn_panel_create(event, &received, 2);
        panel = (__bridge NSPanel *)handle;
        view = (MDNToastView *)panel.contentView;
        NSRect visible = NSScreen.screens.firstObject.visibleFrame;
        NSDictionary *trayData = @{
            @"width": @343, @"margin": @17, @"lines": @2, @"x": @1, @"bottom": @NO,
            @"trayX": @(NSMidX(visible)), @"trayTop": @(NSMaxY(visible) - 30),
            @"profile": @{@"radius": @18},
            @"title": @"部署完成", @"body": @"42 个用例全部通过", @"detail": @"CI · 刚刚",
            @"expand": @"", @"buttons": @[@[@30, @"查看", @"default"]],
            @"close": @YES, @"more": @YES, @"history": @NO, @"enter": @YES, @"replace": @YES, @"reduce": @NO
        };
        show(handle, trayData);
        assert(fabs(NSMaxY(panel.frame) - (NSMaxY(visible) - 36)) < 0.01);
        assert(fabs(NSMidX(panel.frame) - NSMidX(visible)) < 1);
        assert(view.bubbleMask && view.layer.mask == view.bubbleMask);
        assert(fabs(view.bubbleTailX - NSWidth(view.bounds) / 2) <= 1);
        assert(NSHeight(view.bounds) - NSMaxY(view.open.frame) == 8);
        CGRect bubble = CGPathGetBoundingBox(view.bubbleMask.path);
        assert(bubble.size.width == NSWidth(panel.frame) && bubble.size.height == NSHeight(panel.frame));
        assert([view.layer animationForKey:@"pop"].duration == 0.26);
        assert([view.layer animationForKey:@"appear"] && ![view.layer animationForKey:@"slide"]);
        MDNActionButton *bubbleButton = (MDNActionButton *)view.controls.firstObject;
        assert([view hitTest:NSMakePoint(NSMidX(bubbleButton.frame), NSMidY(bubbleButton.frame))] == bubbleButton);
        mdn_panel_hide(handle, false);
        if (!NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
            assert([view.layer animationForKey:@"dismiss"].duration == 0.16);
            assert(![view.layer animationForKey:@"pop"]);
        }
        waitFor(0.2);
        assert(!panel.visible);
        NSMutableDictionary *edgeData = [trayData mutableCopy];
        edgeData[@"trayX"] = @(NSMinX(visible) + 10);
        show(handle, edgeData);
        assert(NSMinX(panel.frame) == round(NSMinX(visible) + 17));
        assert(view.bubbleTailX == 26);
        assert(NSHeight(view.bounds) - NSMaxY(view.open.frame) == 8);
        mdn_panel_hide(handle, true);
        mdn_panel_destroy(handle);
        puts("AppKit panel and island checks passed");
    }
}
