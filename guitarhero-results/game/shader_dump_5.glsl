precision highp int;
#ifdef GL_ES
precision highp float;
#endif

varying vec2 v_texcoord;
varying vec4 v_color;

uniform sampler2D ig_texture_bind;

void main()
{
	gl_FragColor = texture2D(ig_texture_bind, v_texcoord) * v_color;
}