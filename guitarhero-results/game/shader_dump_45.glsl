precision highp int;
//EntryPoint venueVS
#define venueVS main
#define DIFFUSE_MAPPING 1
#define LIGHT_MAPPING 1
#define SILHOUETTE 0
#define LIGHTING_OVERRIDE 1
// Venue Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;
#if DIFFUSE_MAPPING && !SILHOUETTE
uniform mat4 _diffuseMatrix;// : ig_matrix_texture[0];
#endif
#if LIGHT_MAPPING && LIGHTING_OVERRIDE
uniform mat4 _lightMatrix;// : ig_matrix_texture[1];
#endif

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

attribute vec4 ig_vertex_position;
#if DIFFUSE_MAPPING && !SILHOUETTE
attribute vec2 ig_vertex_texcoord0;
#endif
#if LIGHT_MAPPING && LIGHTING_OVERRIDE
attribute vec2 ig_vertex_texcoord1;
#else
attribute vec4 ig_vertex_color;
#endif

#if DIFFUSE_MAPPING && !SILHOUETTE
varying vec2 v_DiffuseTexCoord;
#endif
#if LIGHT_MAPPING && LIGHTING_OVERRIDE
varying vec2 v_LightTexCoord;
#else
varying vec4 v_Color;
#endif

///////////////////////////////////////////////
// Vertex Shader
///////////////////////////////////////////////

void main()
{
	gl_Position = _mvpMatrix * ig_vertex_position;
#if DIFFUSE_MAPPING && !SILHOUETTE
	v_DiffuseTexCoord = (_diffuseMatrix * vec4(ig_vertex_texcoord0.x, ig_vertex_texcoord0.y, 0.0, 1.0)).xy;
#endif
#if LIGHT_MAPPING && LIGHTING_OVERRIDE
	v_LightTexCoord = (_lightMatrix * vec4(ig_vertex_texcoord1.x, ig_vertex_texcoord1.y, 0.0, 1.0)).xy;
#else
	v_Color = ig_vertex_color;
#endif
}