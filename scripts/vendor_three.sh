#!/usr/bin/env bash
# Rebuilds web/vendor/three.min.js: a tree-shaken bundle of the Three.js parts the
# 3D battle viewer uses. Only needed when upgrading Three.js or using a new export.
set -euo pipefail
THREE_VERSION="0.188.0"
ESBUILD_VERSION="0.25.0"
OUT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/web/vendor/three.min.js"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cd "$TMP"
npm init -y >/dev/null
npm install --silent --no-audit --no-fund "three@${THREE_VERSION}" "esbuild@${ESBUILD_VERSION}"
cat > entry.js <<'JS'
export {
  ACESFilmicToneMapping, AdditiveBlending, BackSide, BoxGeometry, BufferAttribute, BufferGeometry,
  CanvasTexture, Color, CubeCamera, CylinderGeometry, DirectionalLight, DoubleSide, DynamicDrawUsage, Group,
  HalfFloatType, HemisphereLight, IcosahedronGeometry, InstancedBufferAttribute,
  InstancedBufferGeometry, InstancedMesh, LinearFilter, LineBasicMaterial, LineSegments, Matrix4,
  Mesh, MeshDepthMaterial, MeshStandardMaterial, OrthographicCamera, PCFShadowMap, PerspectiveCamera, PlaneGeometry, PMREMGenerator,
  PointLight, Points, Quaternion, RepeatWrapping, RGBADepthPacking, Scene, ShaderMaterial, SphereGeometry, Vector2,
  Vector3, Vector4, WebGLCubeRenderTarget, WebGLRenderer, WebGLRenderTarget,
} from "three";
export { OrbitControls } from "three/addons/controls/OrbitControls.js";
export { EffectComposer } from "three/addons/postprocessing/EffectComposer.js";
export { OutputPass } from "three/addons/postprocessing/OutputPass.js";
export { RenderPass } from "three/addons/postprocessing/RenderPass.js";
export { ShaderPass } from "three/addons/postprocessing/ShaderPass.js";
export { UnrealBloomPass } from "three/addons/postprocessing/UnrealBloomPass.js";
JS
npx esbuild entry.js --bundle --minify --format=esm --target=es2022 --legal-comments=none \
  --banner:js="/*! Three.js ${THREE_VERSION} - MIT License - Copyright 2010-2026 three.js authors - https://threejs.org/license */" \
  --outfile="$OUT"
