// clang -fobjc-arc -framework AppKit -framework QuartzCore tools/test-appkit-toast.m -o /tmp/mdn-panel-test
#import "../src/appkit_toast.m"
#include <assert.h>

static int received;
static void event(const void *context, int action, const void *bytes, size_t len) {
    assert(context == &received);
    received = action;
}

static void show(void *panel, NSDictionary *payload) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    mdn_panel_show(panel, data.bytes, data.length);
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
        assert(!view.close.image && !view.more.image);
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
            [view mouseEntered:mouse];
            assert(view.compact);
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.18]];
            assert(!view.compact && !view.message.hidden && !view.more.hidden);
            assert(NSWidth(panel.frame) == 448 && NSMaxY(panel.frame) == edge);
            [view mouseExited:mouse];
        }
        [data removeObjectForKey:@"compactAfter"];
        data[@"page"] = @YES;
        data[@"buttons"] = @[@[@1000, @"第一条"], @[@1001, @"第二条"]];
        show(handle, data);
        assert(NSMaxY(panel.frame) == edge && NSMinY(view.controls[0].frame) > NSMaxY(view.controls[1].frame));
        [view.controls[1] performClick:nil]; assert(received == 1001);
        data[@"form"] = data[@"needsChoice"] = @YES;
        data[@"close"] = data[@"more"] = data[@"taskProgress"] = @NO;
        data[@"title"] = @"部署到哪个环境？";
        data[@"body"] = @"构建 #128 已通过测试，可以发布。";
        data[@"detail"] = @"";
        data[@"percent"] = @"45 秒";
        data[@"expand"] = @"取消";
        data[@"buttons"] = @[@[@40, @"预发"], @[@41, @"生产"], @[@50, @"确认部署"]];
        data[@"comment"] = @"draft";
        show(handle, data);
        assert(!view.controls.lastObject.enabled && !view.commentLabel.hidden);
        assert(NSMinY(view.controls[0].frame) == NSMinY(view.controls[1].frame));
        assert(NSMinY(view.controls[1].frame) > NSMaxY(view.comment.frame));
        assert(NSMinY(view.comment.frame) > NSMaxY(view.controls[2].frame));
        assert(!NSIntersectsRect(view.expand.frame, view.controls[2].frame));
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
        [data removeObjectsForKeys:@[@"page", @"comment", @"buttons", @"form", @"selected", @"needsChoice"]];
        data[@"hidden"] = @YES;
        data[@"title"] = @"通知（内容已隐藏）";
        data[@"body"] = data[@"detail"] = @"";
        [data removeObjectsForKeys:@[@"compactAfter", @"source", @"percent", @"taskProgress"]];
        show(handle, data);
        assert(!view.comment && !view.controls.count && ![view.layer.mask animationForKey:@"shape"] && !view.compact && !view.message.stringValue.length && !view.source.stringValue.length);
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
        mdn_panel_destroy(handle);
        puts("AppKit panel and island checks passed");
    }
}
