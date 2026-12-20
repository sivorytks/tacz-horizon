fn pip_world_views(views: &mut WorldViews<'_>) {
    let req = ::tacz_horizon::client_render::pip_scope::take_camera_request();
    if !req.active {
        return;
    }
    let size = req.size.clamp(64, MAX_WORLD_VIEW_SIDE);
    let cam = DVec3::new(req.camera[0], req.camera[1], req.camera[2]);
    let fov = req.fov_deg.clamp(1.0, 170.0);
    let view = WorldView::new(
        ::tacz_horizon::client_render::pip_scope::TACZ_SCOPE_VIEW_ID,
        cam,
        req.yaw,
        req.pitch,
        fov,
        [size, size],
    )
    .with_roll(req.roll);
    let _ = views.push(view);
}
